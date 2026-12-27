// SPDX-License-Identifier: MIT

use super::{Launcher, opened};
use crate::agent::{self, AgentEvent, AgentIntent, wire::parse_agent_event};
use crowbar_actions::time_format::TimeFormat;
use gpui::{Role, TestAppContext};

#[gpui::test]
fn the_launcher_keeps_the_keyboard_and_the_first_letters_until_the_drawer_draws(cx: &mut TestAppContext) {
    for (query, shortcut, expected) in [("@route", "enter", "map"), ("road", "ctrl-shift-enter", "roadmap")] {
        let (model, launcher, mut win) = opened(cx);
        model.update(cx, |m, _| {
            m.agent = agent::connected_controller();
            m.agent.handle_event(
                parse_agent_event(&serde_json::json!({
                    "event":"threads", "threads":[{"thread":"route", "title":"Route draft"}]
                }))
                .unwrap(),
            );
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        win.simulate_input(query);
        win.simulate_keystrokes(shortcut);
        assert!(win.update(|w, _| w.is_layer_mapped()), "{query}");
        win.simulate_keystrokes("m a p ctrl-enter enter alt-1");
        let drawer = model.read_with(cx, |m, _| {
            assert_eq!(m.agent.current_draft(), expected, "{query}");
            assert!(!m.agent.state().sending());
            m.agent_window.unwrap()
        });
        assert_eq!(launcher.read_with(cx, |v, _| v.query.clone()).unwrap(), query);
        drawer
            .update(cx, |_, w, cx| {
                w.simulate_next_frame(cx);
                assert!(launcher.update(cx, |_, w, _| w.is_layer_mapped()).unwrap());
            })
            .unwrap();
        assert!(!win.update(|w, _| w.is_layer_mapped()), "{query}");
    }
}

#[gpui::test]
fn an_immediate_correction_edits_the_draft_but_leaves_the_search_and_shortcuts_alone(cx: &mut TestAppContext) {
    let (model, launcher, mut win) = opened(cx);
    model.update(cx, |m, _| m.agent = agent::connected_controller());
    win.simulate_input("road");
    win.simulate_keystrokes("ctrl-shift-enter m a z backspace p ctrl-a ctrl-x alt-1 enter");
    assert_eq!(launcher.read_with(cx, |v, _| v.query.clone()).unwrap(), "road");
    model.read_with(cx, |m, _| {
        assert_eq!(m.agent.current_draft(), "roadmap");
        assert!(!m.agent.state().sending());
    });
    model.update(cx, |m, _| m.snapshot.locked = true);
    win.simulate_keystrokes("backspace x");
    assert_eq!(
        model.read_with(cx, |m, _| m.agent.current_draft().to_owned()),
        "roadmap"
    );
}

#[gpui::test]
fn keys_during_a_handoff_cannot_change_a_sent_message_or_answer_a_new_request(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    model.update(cx, |m, _| m.agent = agent::connected_controller());
    win.simulate_input("road");
    win.simulate_keystrokes("ctrl-enter backspace x enter");
    model.read_with(cx, |m, _| {
        assert!(m.agent.state().sending());
        assert_eq!(m.agent.current_draft(), "road");
    });
    let (model, _, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        m.agent.handle_event(
            parse_agent_event(&serde_json::json!({
                "event":"threads","threads":[{"thread":"route","title":"Route draft","waiting":true}]
            }))
            .unwrap(),
        );
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    win.simulate_input("@route");
    win.simulate_keystrokes("enter");
    let event = parse_agent_event(&serde_json::json!({
        "reply":"resumed","thread":"route","working":true,"turns":[{
            "turn":1,"state":"working","message":"Find the route",
            "requests":[{"request":"ask","kind":"command","state":"waiting","detail":"pwd",
                "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}]
        }]
    }))
    .unwrap();
    cx.update(|cx| crate::drawer::handle_agent_event(&model, event, cx));
    win.simulate_keystrokes("alt-1 1 enter x");
    model.read_with(cx, |m, _| {
        assert!(m.agent.pending_ask().is_some());
        assert!(m.agent.state().turns()[0].requests[0].sending.is_none());
        assert!(m.agent.current_draft().is_empty());
    });
}

#[gpui::test]
fn late_input_and_frame_callbacks_cannot_follow_a_different_draft_or_a_new_search(cx: &mut TestAppContext) {
    let (model, launcher, mut win) = opened(cx);
    model.update(cx, |m, _| m.agent = agent::connected_controller());
    win.simulate_input("road");
    win.simulate_keystrokes("ctrl-shift-enter m");
    let drawer = model.read_with(cx, |m, _| crate::drawer::agent_window(m)).unwrap();
    assert_eq!(model.read_with(cx, |m, _| m.agent.current_draft().to_owned()), "roadm");
    drawer
        .update(cx, |view, window, cx| {
            view.action(agent::ThreadAction::New, window, cx);
        })
        .unwrap();
    win.simulate_keystrokes("a p");
    assert!(model.read_with(cx, |m, _| m.agent.current_draft().is_empty()));
    cx.update(|cx| super::toggle(model.clone(), cx));
    win.simulate_input("other");
    drawer.update(cx, |_, w, cx| w.simulate_next_frame(cx)).unwrap();
    win.run_until_parked();
    assert!(win.update(|w, _| w.is_layer_mapped()));
    assert_eq!(launcher.read_with(cx, |v, _| v.query.clone()).unwrap(), "other");
}

#[gpui::test]
fn closing_a_drawer_during_the_handoff_releases_the_launcher(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    model.update(cx, |m, _| m.agent = agent::connected_controller());
    win.simulate_input("road");
    win.simulate_keystrokes("ctrl-shift-enter");
    assert!(win.update(|w, _| w.is_layer_mapped()));
    cx.update(|cx| crate::drawer::put_agent_surface_away(&model, cx));
    win.run_until_parked();
    assert!(!win.update(|w, _| w.is_layer_mapped()));
    assert!(model.read_with(cx, |m, _| m.agent_window.is_none() && m.popover::<Launcher>().is_none()));
}

#[gpui::test]
fn a_project_match_names_each_folder_and_never_opens_a_replacement(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::{DirectoryIdentity, ProjectSummary};
    let (model, handle, mut win) = opened(cx);
    let mut project = ProjectSummary {
        archive: None,
        id: "maps".into(),
        name: "Atlas".into(),
        primary: "/work/Atlas".into(),
        folders: vec!["/north/Maps".into(), "/south/Maps".into(), "/notes/Été".into()],
        folder_identities: [
            ("/work/Atlas".into(), DirectoryIdentity("1:42".into())),
            ("/north/Maps".into(), DirectoryIdentity("1:43".into())),
            ("/south/Maps".into(), DirectoryIdentity("1:44".into())),
        ]
        .into(),
        pinned: false,
        icon: "folder".into(),
        start: Default::default(),
    };
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        m.agent
            .handle_event(AgentEvent::Projects(vec![], vec![project.clone()], None));
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    win.simulate_input("@ atlas  ÉTÉ");
    win.simulate_resize(gpui::size(gpui::px(320.), gpui::px(200.)));
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::ListBoxOption, "Atlas · Été").is_some());
    win.simulate_resize(gpui::size(gpui::px(800.), gpui::px(600.)));
    win.simulate_keystrokes("tab");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::MenuItem, "Open Été in Files").unwrap().disabled);
    win.simulate_keystrokes("escape");
    for (query, location) in [
        ("@north maps", "/north/Maps"),
        ("@north south", "2 matching folders"),
        ("@maps", "2 matching folders"),
    ] {
        win.simulate_keystrokes("ctrl-a");
        win.simulate_input(query);
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
        let (_, row) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::ListBoxOption && node.label() == Some("Atlas"))
            .unwrap();
        assert_eq!(
            row.description(),
            Some(format!("Project · {location}").as_str()),
            "{query}"
        );
    }
    win.simulate_keystrokes("tab down down");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    for path in ["/north/Maps", "/south/Maps"] {
        assert!(
            !tree
                .find(Role::MenuItem, &format!("Open {path} in Files"))
                .unwrap()
                .disabled
        );
    }
    project
        .folder_identities
        .insert("/north/Maps".into(), DirectoryIdentity("1:48".into()));
    project.folders.remove(1);
    model.update(cx, |m, _| {
        m.agent.handle_event(AgentEvent::Projects(vec![], vec![project], None));
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    win.simulate_keystrokes("enter down enter");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    for path in ["/north/Maps", "/south/Maps"] {
        assert!(
            tree.find(Role::MenuItem, &format!("Open {path} in Files"))
                .unwrap()
                .disabled
        );
    }
    assert!(
        !tree
            .find(Role::MenuItem, "Open primary folder in Files")
            .unwrap()
            .disabled
    );
    assert!(handle.read_with(cx, |v, _| v.menu.is_some() && !v.busy).unwrap());
}

#[gpui::test]
fn typing_a_scoped_folder_or_status_never_puts_send_ahead_of_the_match(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        for event in [
            serde_json::json!({"event":"projects","projects":[
                {"id":"maps","name":"Atlas","primary":"/work/Atlas","folders":["/work/Field Maps"]}
            ]}),
            serde_json::json!({"event":"threads","threads":[
                {"thread":"a","title":"Route","waiting":true}
            ]}),
        ] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    for (words, expected) in [
        ("field maps", "crowbaros:project/maps"),
        ("waiting for you", "crowbaros:thread/a"),
    ] {
        win.simulate_keystrokes("ctrl-a");
        win.simulate_input("@");
        for letter in words.chars() {
            win.simulate_input(&letter.to_string());
            win.run_until_parked();
            handle
                .read_with(cx, |v, _| {
                    assert_eq!(
                        v.selected_item().map(|item| item.id.as_str()),
                        Some(expected),
                        "{}",
                        v.query
                    );
                })
                .unwrap();
        }
    }
}

#[gpui::test]
fn enter_leaves_a_missing_thread_number_in_search(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| m.agent = agent::connected_controller());
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    for query in ["@#", "@#2", "@Route #3"] {
        win.simulate_keystrokes("ctrl-a");
        win.simulate_input(query);
        win.run_until_parked();
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert!(!m.agent.state().sending(), "{query}");
            assert!(m.popover::<Launcher>().is_some() && m.agent_window.is_none());
        });
        handle
            .read_with(cx, |v, _| assert!(v.selected_item().is_none()))
            .unwrap();
    }
}

#[gpui::test]
fn entering_agent_search_keeps_requests_ahead_of_recent_projects(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        for event in [
            serde_json::json!({"event":"projects","projects":[{"id":"maps","name":"Atlas","primary":"/work/Atlas"}]}),
            serde_json::json!({"event":"threads","threads":[
                {"thread":"done","title":"Book","state":"done"},
                {"thread":"active","title":"Canal","state":"working"},
                {"thread":"first","title":"Waterfront","state":"working"},
                {"thread":"next","title":"Harbor","state":"working"}
            ]}),
        ] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
        m.agent.handle_event(AgentEvent::Activity {
            working: vec!["active".into(), "first".into(), "next".into()],
            waiting: vec!["first".into(), "next".into()],
        });
        m.launcher_history
            .usage
            .record("crowbaros:project/maps", None, super::super::usage::now())
            .unwrap();
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    for (text, expected) in [
        ("", &["thread/first", "thread/next"][..]),
        (
            "@",
            &[
                "thread/first",
                "thread/next",
                "thread/active",
                "project/maps",
                "thread/done",
            ],
        ),
        ("atlas", &["project/maps"]),
    ] {
        if !text.is_empty() {
            win.simulate_input(text);
        }
        win.run_until_parked();
        handle
            .read_with(cx, |v, _| {
                let ids: Vec<_> = v
                    .matches
                    .iter()
                    .take(expected.len())
                    .map(|hit| v.items[hit.index].id.trim_start_matches("crowbaros:"))
                    .collect();
                assert_eq!(ids, expected, "{}", v.query);
                assert_eq!(v.selected, 0);
            })
            .unwrap();
    }
}

#[gpui::test]
fn tied_thread_results_follow_activity_then_lever_order_and_keep_the_highlight(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        m.agent.handle_event(
            parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                {"thread":"z","title":"Route","state":"done","started":4,"updated":4},
                {"thread":"y","title":"Route","state":"done","started":3,"updated":3},
                {"thread":"x","title":"Route","state":"done","started":2,"updated":2},
                {"thread":"a","title":"Route","state":"done","started":1,"updated":1}
            ]}))
            .unwrap(),
        );
    });
    for (busy, expected) in [(true, ["y", "x", "z", "a"]), (false, ["z", "y", "x", "a"])] {
        model.update(cx, |m, _| {
            m.agent.handle_event(AgentEvent::Activity {
                working: if busy { vec!["x".into(), "y".into()] } else { Vec::new() },
                waiting: if busy { vec!["y".into()] } else { Vec::new() },
            });
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        if busy {
            win.simulate_input("@route");
        }
        win.run_until_parked();
        handle
            .read_with(cx, |v, _| {
                let order: Vec<_> = v.matches.iter().map(|hit| v.items[hit.index].id.as_str()).collect();
                assert_eq!(order, expected.map(|id| format!("crowbaros:thread/{id}")));
                assert_eq!(v.selected_item().unwrap().id, "crowbaros:thread/y");
            })
            .unwrap();
    }
    win.simulate_keystrokes("enter");
    model.read_with(cx, |m, _| assert_eq!(m.agent.state().thread(), Some("y")));
}

#[gpui::test]
fn only_an_unscoped_or_agent_query_with_no_strong_match_offers_to_send(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.apps[0].description = "Things to summarize in Downloads".into();
        m.agent = agent::connected_controller();
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    for (text, expected) in [
        ("why is my fan loud", Some("crowbaros:ask")),
        ("@ why is my fan loud", Some("crowbaros:ask")),
        ("summarize downloads", Some("crowbaros:ask")),
        ("App 04", Some("4.desktop")),
        ("scrnsht", Some("crowbaros:screenshot")),
        ("snip", Some("crowbaros:screenshot")),
        ("> why is my fan loud", None),
        (": why is my fan loud", None),
        ("# why is my fan loud", None),
        ("@", None),
        ("7+8", None),
    ] {
        win.simulate_keystrokes("ctrl-a backspace");
        win.simulate_input(text);
        win.run_until_parked();
        handle
            .read_with(cx, |v, _| {
                assert_eq!(v.selected_item().map(|item| item.id.as_str()), expected, "{text}");
                assert!(!v.busy);
            })
            .unwrap();
        model.read_with(cx, |m, _| assert!(!m.agent.state().sending()));
    }
}

#[gpui::test]
fn enter_sends_the_question_while_shortcuts_draft_even_when_an_app_matches(cx: &mut TestAppContext) {
    for (text, key, send) in [
        ("why is my fan loud", "enter", true),
        ("App 04", "ctrl-enter", true),
        ("1280 * 1.25", "ctrl-enter", true),
        (":resolution", "ctrl-enter", true),
        ("#workspace 2", "ctrl-shift-enter", false),
        ("App 04", "tab ctrl-enter", true),
        ("@why is my fan loud", "ctrl-shift-enter", false),
        ("App 04", "ctrl-shift-enter", false),
        ("why is my fan loud", "shift-enter", false),
        ("why is my fan loud", "tab down enter", false),
    ] {
        let (model, _, mut win) = opened(cx);
        model.update(cx, |m, _| m.agent = agent::connected_controller());
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        win.simulate_input(text);
        win.run_until_parked();
        if text.starts_with("why") {
            let tree = crowbar_ui::assert_window_tree(&mut win);
            assert!(tree.find(Role::Status, "Enter send").is_some());
            assert_eq!(
                tree.find(Role::ListBoxOption, "Ask Agent: “why is my fan loud”")
                    .unwrap()
                    .selected,
                Some(true)
            );
        }
        win.simulate_keystrokes(key);
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert!(m.popover::<Launcher>().is_none(), "{key}");
            assert!(m.agent_window.is_some());
            assert_eq!(
                m.agent.current_draft(),
                crate::launcher::Query::parse(text).text,
                "{key}"
            );
            assert_eq!(m.agent.state().sending(), send, "{key}");
            assert!(m.launcher_history.usage.entries().is_empty());
        });
    }
}

fn assert_ask_row(win: &mut gpui::VisualTestContext, detail: &str, hint: &str) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let option = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::ListBoxOption && node.label() == Some("Ask Agent: “why is my fan loud”"))
        .unwrap();
    assert_eq!(option.1.description(), Some(detail));
    assert!(
        crowbar_ui::assert_window_tree(win).find(Role::Status, hint).is_some(),
        "{hint}"
    );
}

#[gpui::test]
fn the_ask_row_explains_setup_and_keeps_the_question_unsent(cx: &mut TestAppContext) {
    for (online, harness, detail) in [
        (false, false, "Lever is offline · Open a draft in the Agent’s surface"),
        (true, false, "No harness is on · Open the Agent’s surface for setup"),
        (true, true, "Finish Model setup in Lever Settings to send"),
    ] {
        let (model, _, mut win) = opened(cx);
        model.update(cx, |m, _| {
            m.agent = agent::AgentController::new(true);
            if online {
                m.agent = agent::connected_controller();
                let harnesses: Vec<_> = harness
                    .then(|| serde_json::json!({"id":"harness-1","name":"OpenCode"}))
                    .into_iter()
                    .collect();
                m.agent.handle_event(
                    parse_agent_event(&serde_json::json!({
                        "reply":"status","version":"0.1.0","harness_started":false,"harnesses":harnesses,
                        "free_hosted_models":false,"models_chosen":false
                    }))
                    .unwrap(),
                );
                assert_eq!(m.agent.state().no_harness(), !harness);
            }
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        win.simulate_input("why is my fan loud");
        win.run_until_parked();
        assert_ask_row(&mut win, detail, "Enter open");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert!(m.agent_window.is_some());
            assert_eq!(m.agent.current_draft(), "why is my fan loud");
            assert!(!m.agent.state().sending());
        });
    }
}

#[gpui::test]
fn reconnecting_cannot_turn_open_draft_into_send(cx: &mut TestAppContext) {
    for (start_online, menu_open, key, send) in [
        (false, false, "enter", false),
        (true, false, "enter", false),
        (false, true, "enter", false),
        (true, true, "enter", false),
        (false, false, "tab enter", false),
        (false, false, "ctrl-enter", true),
        (false, false, "backspace enter", true),
    ] {
        let (model, handle, mut win) = opened(cx);
        let update = |cx: &mut TestAppContext, online| {
            model.update(cx, |m, _| {
                m.agent = if online {
                    agent::connected_controller()
                } else {
                    agent::AgentController::new(true)
                };
            });
            cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        };
        update(cx, start_online);
        win.simulate_input("why is my fan loud");
        win.run_until_parked();
        update(cx, false);
        win.run_until_parked();
        assert_ask_row(
            &mut win,
            "Lever is offline · Open a draft in the Agent’s surface",
            "Enter open",
        );
        if menu_open {
            win.simulate_keystrokes("tab");
            win.run_until_parked();
        }
        update(cx, true);
        handle.update(cx, |v, _, cx| v.history_loaded(cx)).unwrap();
        win.run_until_parked();
        if menu_open {
            let tree = crowbar_ui::assert_window_tree(&mut win);
            assert!(!tree.find(Role::MenuItem, "Draft in Agent…").unwrap().disabled);
        } else {
            assert_ask_row(&mut win, "Open a draft · Ctrl+Enter to send", "Enter open");
        }
        if key.starts_with("backspace") {
            win.simulate_input("?");
            win.run_until_parked();
        }
        win.simulate_keystrokes(key);
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert!(m.popover::<Launcher>().is_none(), "{key}");
            assert_eq!(m.agent.current_draft(), "why is my fan loud", "{key}");
            assert_eq!(m.agent.state().sending(), send, "{key}");
        });
    }
}

#[gpui::test]
fn the_ask_hint_and_send_follow_the_new_threads_harness_even_when_another_thread_is_open(cx: &mut TestAppContext) {
    for (default, current, send) in [("locked", "ready", false), ("ready", "locked", true)] {
        let (model, _, mut win) = opened(cx);
        model.update(cx, |m, _| {
            m.agent = agent::connected_controller();
            m.agent.handle_event(AgentEvent::Instances(
                serde_json::from_value(serde_json::json!({
                    "instances": [
                        {"id":"opencode","name":"OpenCode","enabled":true,"kind":"opencode","program":"opencode","state":default},
                        {"id":"spare","name":"Spare","enabled":true,"kind":"opencode","program":"opencode","state":current}
                    ],
                    "new_thread":{"instance":"opencode"}
                })).unwrap(),
            ));
            m.agent.handle_intent(AgentIntent::Action(agent::ThreadAction::Open("work".into())));
            m.agent.handle_event(parse_agent_event(&serde_json::json!({
                "reply":"resumed", "thread":"work", "instance":"spare", "turns":[]
            })).unwrap());
            assert_eq!(m.agent.state().active_instance(), Some("spare"));
            assert_eq!(m.agent.state().can_send(), !send);
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        win.simulate_input("why is my fan loud");
        win.run_until_parked();
        if send {
            assert_ask_row(
                &mut win,
                "Start a new thread in the Agent’s surface · Ctrl+Enter",
                "Enter send",
            );
        } else {
            assert_ask_row(
                &mut win,
                "OpenCode (Locked) · Open a draft in the Agent’s surface",
                "Enter open",
            );
        }
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert_eq!(m.agent.state().active_instance(), Some("opencode"));
            assert_eq!(m.agent.state().sending(), send);
            assert_eq!(m.agent.current_draft(), "why is my fan loud");
        });
    }
}

#[gpui::test]
fn the_ask_shortcut_needs_text_after_the_scope(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    super::windows::install(&model, cx);
    for (scope, term) in [
        (">", "screenshot"),
        (":", "sound"),
        ("#", "workspace"),
        ("#", "no such open window"),
        ("@", "why is my fan loud"),
        ("", "7+8"),
    ] {
        win.simulate_keystrokes("ctrl-a backspace");
        win.simulate_input(scope);
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Status, "Ctrl+Enter Ask Agent").is_none(), "{scope}");
        win.simulate_keystrokes("ctrl-enter");
        win.run_until_parked();
        assert!(model.read_with(cx, |m, _| m.agent_window.is_none()));
        win.simulate_input(term);
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(
            tree.find(Role::Status, "Ctrl+Enter Ask Agent").is_some(),
            "{scope}{term}"
        );
    }
}

#[gpui::test]
fn an_unavailable_drawer_leaves_the_launcher_query_ready_to_retry(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| m.agent = agent::connected_controller());
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    win.simulate_input("why is my fan loud");
    win.run_until_parked();
    handle
        .update(cx, |view, window, cx| {
            view.finish_agent_action(false, None, window, cx);
        })
        .unwrap();
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(
        tree.find(Role::Alert, "Could not open the Agent’s surface. Try again.")
            .is_some()
    );
    model.read_with(cx, |m, _| {
        assert!(m.popover::<Launcher>().is_some());
        assert!(!m.agent.state().sending());
        assert!(m.launcher_history.usage.entries().is_empty());
    });
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.popover::<Launcher>().is_none());
        assert!(m.agent.state().sending());
        assert_eq!(m.agent.current_draft(), "why is my fan loud");
    });
}

#[gpui::test]
fn launcher_handoffs_preserve_an_unfinished_project_form_and_the_query(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        for event in [
            serde_json::json!({"event":"threads","threads":[{"thread":"a","title":"Design review"}]}),
            serde_json::json!({"event":"projects","projects":[{"id":"notes","name":"Notes","primary":"/work/Notes"}]}),
        ] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
        m.agent.handle_intent(AgentIntent::DrawerOpened);
        m.agent
            .handle_intent(AgentIntent::Action(agent::ThreadAction::AddProject));
        m.agent
            .handle_intent(AgentIntent::Action(agent::ThreadAction::PickProjectPlace(
                "~/Projects".into(),
            )));
        m.agent
            .handle_intent(AgentIntent::ProjectNameChanged("Manuscript".into()));
        assert_eq!(m.agent.project().name, "Manuscript");
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    let blocked = "Finish the current action in the Agent’s surface first.";
    for (query, keys, message) in [
        ("why is my fan loud", "ctrl-enter", blocked),
        ("@Notes", "tab down enter", blocked),
        (
            "@Design review",
            "enter",
            "Threads are unavailable. Check the Agent’s surface.",
        ),
        (
            "@Notes",
            "enter",
            "Projects are unavailable. Check the Agent’s surface.",
        ),
    ] {
        win.simulate_keystrokes("ctrl-a backspace");
        win.simulate_input(query);
        win.simulate_keystrokes(keys);
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert_eq!(m.agent.project().name, "Manuscript", "{query} {keys}");
            assert!(m.popover::<Launcher>().is_some());
            assert!(!m.agent.state().sending());
        });
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Alert, message).is_some(), "{query} {keys}");
        handle.read_with(cx, |v, _| assert_eq!(v.query, query)).unwrap();
    }
}

#[gpui::test]
fn an_agent_handoff_uses_the_launchers_display_when_it_is_not_first(cx: &mut TestAppContext) {
    use crate::quick_status::OutputScale;
    let (model, _, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        m.displays = vec!["Left".into(), "Here".into()];
        m.quick_status.display_scale.outputs = [("Left", -1920), ("Here", 0)]
            .map(|(name, x)| OutputScale {
                name: name.into(),
                x,
                y: 0,
                width: 3840,
                height: 2160,
                scale_120: 240,
            })
            .into();
    });
    win.simulate_input("what time is it");
    win.simulate_keystrokes("ctrl-shift-enter");
    win.run_until_parked();
    let drawer = model.read_with(cx, |m, _| crate::drawer::agent_window(m)).unwrap();
    drawer
        .read_with(cx, |surface, _| assert_eq!(surface.output, "Here"))
        .unwrap();
}

#[gpui::test]
fn about_an_item_only_prefills_an_unsent_draft(cx: &mut TestAppContext) {
    for (query, title) in [
        ("App 04", "App 04"),
        (":resolution", "Studio Settings › Displays"),
        (":harnesses", "Lever Settings › Harnesses"),
        ("#notes", "Work notes"),
    ] {
        let (model, _, mut win) = opened(cx);
        if query == "#notes" {
            super::windows::install(&model, cx);
        } else {
            model.update(cx, |m, _| m.agent = agent::connected_controller());
        }
        win.simulate_input(query);
        win.simulate_keystrokes("tab a b o u t enter");
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert_eq!(m.agent.current_draft(), format!("Tell me about {title}"), "{query}");
            assert!(m.agent_window.is_some());
            assert!(!m.agent.state().sending());
            assert!(!m.agent.has_staged_quotes());
            assert_eq!(m.agent.current_clipboard_share(), agent::ClipboardShareMode::Off);
            assert_eq!(m.agent.current_visual_share(), agent::VisualShareMode::Off);
            assert_eq!(m.agent.current_use_share(), agent::VisualShareMode::Off);
        });
    }
}

#[gpui::test]
fn the_launcher_distinguishes_matching_threads_before_and_after_they_change_state(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        m.agent.handle_event(
            parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                {"thread":"a","title":"Copy notes","started":102,"state":"failed","harness_name":"Test"},
                {"thread":"b","title":"Copy notes","started":101,"state":"stopped","harness_name":"Test"},
                {"thread":"c","title":"Copy notes","started":100,"archived":true}
            ]}))
            .unwrap(),
        );
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    win.simulate_input("@copy notes");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    for number in [1, 2] {
        assert!(
            tree.find(Role::ListBoxOption, &format!("Copy notes #{number}"))
                .is_some()
        );
    }
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("@copy notes #1");
    win.run_until_parked();
    handle
        .read_with(cx, |v, _| {
            let item = v.selected_item().unwrap();
            assert_eq!(item.id, "crowbaros:thread/b");
            assert_eq!(item.folded, "copy notes");
        })
        .unwrap();
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("@failed");
    win.run_until_parked();
    handle
        .read_with(cx, |v, _| {
            let row = v.selected_item().unwrap();
            assert_eq!(row.id, "crowbaros:thread/a");
            assert_eq!(row.title, "Copy notes #2");
            assert_eq!(row.kind.label(), "Failed");
        })
        .unwrap();
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("@copy notes");
    for (working, waiting, expected) in [
        (vec!["a"], vec![], "Working"),
        (vec!["a"], vec!["a"], "Waiting for you"),
        (vec![], vec![], "Failed"),
    ] {
        model.update(cx, |m, _| {
            m.agent.handle_event(AgentEvent::Activity {
                working: working.into_iter().map(str::to_string).collect(),
                waiting: waiting.into_iter().map(str::to_string).collect(),
            });
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        win.run_until_parked();
        handle
            .read_with(cx, |v, _| {
                let find = |id: &str| v.items.iter().find(|i| i.id == id).unwrap();
                let newer = find("crowbaros:thread/a");
                let older = find("crowbaros:thread/b");
                assert_eq!(newer.title, "Copy notes #2");
                assert_eq!(older.title, "Copy notes #1");
                assert_ne!(newer.subtitle, older.subtitle);
                assert!(newer.subtitle.contains("Started "));
                assert!(older.subtitle.contains("Started "));
                assert_eq!(newer.kind.label(), expected);
                assert_eq!(older.kind.label(), "Stopped");
            })
            .unwrap();
    }
}

#[gpui::test]
fn an_open_launcher_tells_threads_with_one_title_apart_in_the_new_time_format(cx: &mut TestAppContext) {
    let (updates, heard) = async_channel::bounded(1);
    let (model, launcher, win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        m.agent.handle_event(
            parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                {"thread":"a","title":"Copy notes","started":1_760_000_000},
                {"thread":"b","title":"Copy notes","started":1_760_000_060}
            ]}))
            .unwrap(),
        );
    });
    cx.update(|cx| {
        crate::launcher::refresh_entries(&model, cx);
        crowbar_ui::time_format::install((), heard, cx);
        crate::follow_time_format(&model, cx);
    });
    let at = chrono::DateTime::from_timestamp_secs(1_760_000_000)
        .unwrap()
        .with_timezone(&chrono::Local);
    for (format, style) in [
        (TimeFormat::TwentyFourHour, ", %H:%M:%S"),
        (TimeFormat::TwelveHour, ", %-I:%M:%S %p"),
    ] {
        updates.force_send(format).unwrap();
        win.run_until_parked();
        let shown = launcher
            .read_with(cx, |v, _| {
                let item = v.items.iter().find(|i| i.id == "crowbaros:thread/a").unwrap();
                item.subtitle.clone()
            })
            .unwrap();
        assert!(shown.ends_with(&at.format(style).to_string()), "{format:?}: {shown}");
    }
}

#[gpui::test]
fn the_launcher_keeps_the_list_number_and_withdraws_the_offer_to_answer_after_stop(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        m.agent.handle_intent(AgentIntent::DrawerOpened);
        m.agent.handle_intent(AgentIntent::Action(agent::ThreadAction::New));
        m.agent.handle_intent(AgentIntent::DraftChanged("Harbor".into()));
        m.agent.handle_event(
            parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                {"thread":"a","title":"Harbor","started":101,"working":true,"waiting":true,"state":"working"},
                {"thread":"b","title":"Harbor","started":102,"project":"other","state":"done"}
            ]}))
            .unwrap(),
        );
    });
    win.simulate_input("@harbor");
    for (step, expected) in ["Waiting for you", "Stopping", "Stopping", "Updating"]
        .into_iter()
        .enumerate()
    {
        model.update(cx, |m, _| match step {
            1 => {
                m.agent.handle_intent(AgentIntent::StopListed("a".into()));
                assert!(m.agent.stopping_threads().contains("a"));
            }
            2 | 3 => {
                let ids = if step == 2 { vec!["a".to_owned()] } else { vec![] };
                m.agent.handle_event(AgentEvent::Activity {
                    working: ids.clone(),
                    waiting: ids,
                });
            }
            _ => {}
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        win.run_until_parked();
        handle
            .read_with(cx, |v, _| {
                let find = |id: &str| v.items.iter().find(|i| i.id == id).unwrap();
                let row = find("crowbaros:thread/a");
                assert_eq!(row.title, "Harbor #2");
                assert_eq!(find("crowbaros:thread/b").title, "Harbor");
                assert_eq!(row.kind.label(), expected, "{step}");
                assert_eq!(row.kind.waiting(), step == 0);
            })
            .unwrap();
    }
}

#[gpui::test]
fn the_launcher_opens_the_bound_conversation_and_offers_new_thread_and_details_separately(cx: &mut TestAppContext) {
    for keys in ["enter", "tab down enter", "tab d e t a i l s enter"] {
        let (model, _, mut win) = opened(cx);
        model.update(cx, |m, _| {
            m.agent = agent::connected_controller();
            for event in [
                serde_json::json!({"event":"projects","projects":[
                    {"id":"maps","name":"Atlas","primary":"/work/Atlas"}
                ]}),
                serde_json::json!({"event":"threads","threads":[
                    {"thread":"newer","title":"Independent","project":"maps","cwd":"/work/Atlas"},
                    {"thread":"main","title":"Index","project":"maps","cwd":"/work/Atlas","conversation":true}
                ]}),
            ] {
                m.agent.handle_event(parse_agent_event(&event).unwrap());
            }
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        win.simulate_input("@Atlas");
        win.run_until_parked();
        win.simulate_keystrokes(keys);
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert!(!m.agent.state().sending());
            match keys {
                "enter" => assert_eq!(m.agent.state().thread(), Some("main")),
                "tab down enter" => {
                    assert_eq!(m.agent.state().draft_project().unwrap().id, "maps");
                    assert!(m.agent.state().thread().is_none());
                    assert!(
                        !m.agent
                            .render_snapshot()
                            .unsent_threads
                            .iter()
                            .any(|draft| draft.conversation)
                    );
                }
                _ => assert!(
                    matches!(&m.agent.project().panel, agent::controller::ProjectPanel::Inspect(id) if id == "maps")
                ),
            }
        });
    }
}

#[gpui::test]
fn a_new_title_cannot_take_enter_from_a_matching_thread_or_project(cx: &mut TestAppContext) {
    for (term, first, edit) in [
        ("Harbor", "crowbaros:thread/a", false),
        ("Harbor", "crowbaros:thread/a", true),
        ("Atlas", "crowbaros:project/maps", false),
    ] {
        let (model, handle, mut win) = opened(cx);
        model.update(cx, |m, _| {
            m.agent = agent::connected_controller();
            m.agent.handle_event(
                parse_agent_event(&serde_json::json!({"event":"projects","projects":[
                    {"id":"maps","name":"Atlas notes","primary":"/work/Atlas"}
                ]}))
                .unwrap(),
            );
        });
        for (title, state) in [("Checking the route", "working"), (term, "done")] {
            model.update(cx, |m, _| {
                m.agent.handle_event(
                    parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                        {"thread":"a","title":"Harbor maps","state":"done"},
                        {"thread":"b","title":title,"state":state}
                    ]}))
                    .unwrap(),
                );
            });
            cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
            if state == "working" {
                win.simulate_input(&format!("@{term}"));
            }
            win.run_until_parked();
            handle
                .read_with(cx, |v, _| assert_eq!(v.selected_item().unwrap().id, first))
                .unwrap();
        }
        if edit {
            win.simulate_keystrokes("backspace r");
            win.run_until_parked();
        }
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            if term == "Atlas" {
                assert_eq!(m.agent.state().draft_project().unwrap().id, "maps");
                assert!(m.agent.render_snapshot().unsent_threads.iter().any(|d| d.conversation));
                assert!(m.agent.state().thread().is_none());
            } else {
                assert_eq!(m.agent.state().thread(), Some(if edit { "b" } else { "a" }));
            }
            assert!(!m.agent.state().sending());
        });
    }
}

#[gpui::test]
fn a_selected_thread_cannot_drop_back_to_sending_a_loose_match(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| m.agent = agent::connected_controller());
    for title in ["Harbor location Z", "Another title"] {
        model.update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                    {"thread":"a","title":title,"state":"done"}
                ]}))
                .unwrap(),
            );
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        win.run_until_parked();
        if title == "Harbor location Z" {
            win.simulate_input("@hz");
            win.run_until_parked();
            handle
                .read_with(cx, |v, _| assert_eq!(v.selected_item().unwrap().id, "crowbaros:ask"))
                .unwrap();
            win.simulate_keystrokes("down");
            win.run_until_parked();
            handle
                .read_with(cx, |v, _| {
                    assert_eq!(v.selected_item().unwrap().id, "crowbaros:thread/a");
                })
                .unwrap();
        }
    }
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(!m.agent.state().sending());
        assert!(m.popover::<Launcher>().is_some());
        assert!(m.agent_window.is_none());
    });
}

#[gpui::test]
fn activity_search_keeps_the_selected_thread_when_it_starts_waiting(cx: &mut TestAppContext) {
    for (second, edit) in [(false, false), (true, false), (true, true)] {
        let (model, handle, mut win) = opened(cx);
        model.update(cx, |m, _| m.agent = agent::connected_controller());
        for (title, waiting) in [("Ferry", false), ("Ferry", true), ("Pier map", true)] {
            model.update(cx, |m, _| {
                m.agent.handle_event(
                    parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                        {"thread":"a","title":title,"state":"working","working":true},
                        {"thread":"b","title":"Timetable","state":"working","archived":!second}
                    ]}))
                    .unwrap(),
                );
                m.agent.handle_event(AgentEvent::Activity {
                    working: if second {
                        vec!["a".into(), "b".into()]
                    } else {
                        vec!["a".into()]
                    },
                    waiting: if waiting { vec!["a".into()] } else { vec![] },
                });
            });
            cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
            if !waiting {
                win.simulate_input("@working");
            }
            win.run_until_parked();
            let tree = crowbar_ui::assert_window_tree(&mut win);
            assert_eq!(
                tree.find(Role::ListBoxOption, title).map(|n| n.selected),
                Some(Some(true))
            );
            let label = if waiting { "Waiting for you" } else { "Working" };
            assert!(tree.find(Role::Status, label).is_some());
            assert_eq!(tree.find(Role::Status, "Thread updated").is_some(), waiting);
            handle
                .read_with(cx, |v, _| {
                    assert_eq!(v.selected_item().unwrap().id, "crowbaros:thread/a");
                    assert_eq!(v.matches.len(), 1 + usize::from(second));
                    assert_eq!(v.query, "@working");
                })
                .unwrap();
        }
        if edit {
            win.simulate_keystrokes("backspace g");
            win.run_until_parked();
            let tree = crowbar_ui::assert_window_tree(&mut win);
            assert!(tree.find(Role::ListBoxOption, "Pier map").is_none());
            assert!(tree.find(Role::Status, "Thread updated").is_none());
        }
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert_eq!(m.agent.state().thread(), Some(if edit { "b" } else { "a" }));
            assert_eq!(m.agent.state().waiting_threads(), ["a"]);
            assert!(!m.agent.state().sending());
        });
    }
}

#[gpui::test]
fn finishing_the_selected_request_cannot_give_enter_to_another_thread(cx: &mut TestAppContext) {
    for query in ["", "waiting", "@waiting"] {
        let (model, handle, mut win) = opened(cx);
        model.update(cx, |m, _| {
            m.agent = agent::connected_controller();
            m.agent.handle_event(
                parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                    {"thread":"a","title":"Ferry","state":"done"},
                    {"thread":"b","title":"Timetable","state":"working"}
                ]}))
                .unwrap(),
            );
        });
        for pending in [true, false] {
            model.update(cx, |m, _| {
                m.agent.handle_event(AgentEvent::Activity {
                    working: vec![],
                    waiting: if pending {
                        vec!["a".into(), "b".into()]
                    } else {
                        vec!["b".into()]
                    },
                });
            });
            cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
            if pending && !query.is_empty() {
                win.simulate_input(query);
            }
            win.run_until_parked();
            handle
                .read_with(cx, |v, _| {
                    let row = v.selected_item().unwrap();
                    assert_eq!(row.id, "crowbaros:thread/a", "{query:?} pending {pending}");
                    assert_eq!(row.kind.label(), if pending { "Waiting for you" } else { "Done" });
                    if query.is_empty() && !pending {
                        assert_eq!(v.matches.len(), 8);
                        assert_eq!(v.items[v.matches[7].index].id, "crowbaros:applications");
                        assert!(v.items[v.matches[0].index].kind.waiting());
                        assert_eq!(v.selected, 1);
                    }
                })
                .unwrap();
        }
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert_eq!(m.agent.state().thread(), Some("a"));
            assert_eq!(m.agent.state().waiting_threads(), ["b"]);
            assert!(!m.agent.state().sending());
        });
    }
}

#[gpui::test]
fn a_renamed_thread_or_project_cannot_silently_select_the_next_result(cx: &mut TestAppContext) {
    for project in [false, true] {
        let (model, handle, mut win) = opened(cx);
        model.update(cx, |m, _| m.agent = agent::connected_controller());
        for name in ["Ferry", "Island map"] {
            let event = if project {
                serde_json::json!({"event":"projects","projects":[
                    {"id":"a","name":name,"primary":"/work/first"},
                    {"id":"b","name":"Ferry schedule","primary":"/work/second"}
                ]})
            } else {
                serde_json::json!({"event":"threads","threads":[
                    {"thread":"a","title":name,"state":"done"},
                    {"thread":"b","title":"Ferry schedule","state":"done"}
                ]})
            };
            model.update(cx, |m, _| m.agent.handle_event(parse_agent_event(&event).unwrap()));
            cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
            if name == "Ferry" {
                win.simulate_input("@ferry");
                win.run_until_parked();
                handle
                    .read_with(cx, |v, _| assert_eq!(v.selected_item().unwrap().title, name))
                    .unwrap();
            }
        }
        handle.update(cx, |v, _, cx| v.history_loaded(cx)).unwrap();
        win.simulate_keystrokes("tab enter");
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert!(m.agent_window.is_none());
            assert!(!m.agent.state().sending());
        });
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert_eq!(
            tree.find(Role::ListBoxOption, "Ferry schedule").unwrap().selected,
            Some(false)
        );
        assert!(tree.find(Role::Status, "Enter open").is_none());
        assert!(tree.find(Role::Status, "No longer matches").is_some());
        win.simulate_keystrokes("backspace y");
        win.run_until_parked();
        handle
            .read_with(cx, |v, _| {
                assert_eq!(v.selected_item().unwrap().title, "Ferry schedule");
            })
            .unwrap();
    }
}

#[gpui::test]
fn removing_the_selected_thread_requires_a_fresh_choice(cx: &mut TestAppContext) {
    for pointer in [false, true] {
        let (model, handle, mut win) = opened(cx);
        model.update(cx, |m, _| m.agent = agent::connected_controller());
        let refresh = |archived: bool, cx: &mut TestAppContext| {
            model.update(cx, |m, _| {
                m.agent.handle_event(
                    parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                        {"thread":"a","title":"Ferry","state":"working","archived":archived},
                        {"thread":"b","title":"Timetable","state":"working"}
                    ]}))
                    .unwrap(),
                );
            });
            cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        };
        refresh(false, cx);
        win.simulate_input("@working");
        win.run_until_parked();
        handle
            .read_with(cx, |v, _| {
                assert_eq!(v.selected_item().unwrap().id, "crowbaros:thread/a");
            })
            .unwrap();
        let pressed = pointer.then(|| {
            let position = super::control_center(&mut win, Role::ListBoxOption, "Ferry");
            win.simulate_mouse_down(position, gpui::MouseButton::Left, Default::default());
            position
        });
        refresh(true, cx);
        handle.update(cx, |v, _, cx| v.history_loaded(cx)).unwrap();
        win.run_until_parked();
        if let Some(position) = pressed {
            win.simulate_mouse_up(position, gpui::MouseButton::Left, Default::default());
            win.run_until_parked();
        }
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert!(m.agent.state().thread().is_none());
            assert!(!m.agent.state().sending());
        });
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Status, "Thread unavailable").is_some());
        assert!(tree.find(Role::ListBoxOption, "Ferry").is_none());
        assert_eq!(
            tree.find(Role::ListBoxOption, "Timetable").unwrap().selected,
            Some(false)
        );
        if let Some(position) = pressed {
            win.simulate_click(position, Default::default());
        } else {
            win.simulate_keystrokes("down enter");
        }
        win.run_until_parked();
        model.read_with(cx, |m, _| assert_eq!(m.agent.state().thread(), Some("b")));
    }
}

#[gpui::test]
fn empty_activity_searches_cannot_send_the_status_as_a_question(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| m.agent = agent::connected_controller());
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    for query in [
        "@working",
        "@Waiting",
        "@ Waiting   for you ",
        "@ask pending",
        "@queued",
        "@stopping",
        "@stopped",
        "@failed",
        "@interrupted",
        "@done",
        "@idle",
        "@unknown",
        "@updating",
    ] {
        win.simulate_keystrokes("ctrl-a");
        win.simulate_input(query);
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Status, "No results found").is_some(), "{query}");
        assert!(tree.find(Role::Status, "Enter send").is_none(), "{query}");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert!(!m.agent.state().sending(), "{query}");
            assert!(m.agent_window.is_none() && m.popover::<Launcher>().is_some(), "{query}");
        });
        handle
            .read_with(cx, |v, _| assert!(v.selected_item().is_none(), "{query}"))
            .unwrap();
    }
    win.simulate_keystrokes("ctrl-enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| assert!(m.agent.state().sending()));
}

#[gpui::test]
fn an_activity_search_puts_live_work_ahead_of_a_matching_title(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        m.agent.handle_event(
            parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                {"thread":"a","title":"Working","state":"done"},
                {"thread":"b","title":"Waiting","state":"done"},
                {"thread":"c","title":"Ferry schedule","state":"working"},
                {"thread":"d","title":"Pier map","state":"working"}
            ]}))
            .unwrap(),
        );
        m.agent.handle_event(AgentEvent::Activity {
            working: vec!["c".into(), "d".into()],
            waiting: vec!["d".into()],
        });
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    for (query, ids) in [
        ("@working", ["c", "a"]),
        ("@waiting", ["d", "b"]),
        ("working", ["a", "c"]),
    ] {
        win.simulate_keystrokes("ctrl-a");
        win.simulate_input(query);
        win.run_until_parked();
        handle
            .read_with(cx, |v, _| {
                let threads: Vec<_> = v
                    .matches
                    .iter()
                    .filter_map(|hit| match &v.items[hit.index].kind {
                        crate::launcher::ItemKind::Thread { id, .. } => Some(id.as_str()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(threads, ids, "{query}");
            })
            .unwrap();
    }
}

#[gpui::test]
fn finishing_the_last_matching_thread_cannot_turn_enter_into_send(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        m.agent.handle_event(
            parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                {"thread":"a","title":"Harbor","state":"working","working":true}
            ]}))
            .unwrap(),
        );
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    win.simulate_input("@working");
    win.run_until_parked();
    handle
        .read_with(cx, |v, _| {
            assert_eq!(v.selected_item().unwrap().id, "crowbaros:thread/a");
        })
        .unwrap();
    model.update(cx, |m, _| {
        m.agent.handle_event(AgentEvent::Activity {
            working: vec![],
            waiting: vec![],
        });
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                {"thread":"a","title":"Harbor","state":"done"}
            ]}))
            .unwrap(),
        );
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "Done").is_some());
    assert!(tree.find(Role::Status, "Thread updated").is_some());
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(!m.agent.state().sending());
        assert_eq!(m.agent.state().thread(), Some("a"));
    });
    cx.update(|cx| crate::launcher::toggle(model.clone(), cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("@how do I start");
    win.run_until_parked();
    handle
        .read_with(cx, |v, _| assert_eq!(v.selected_item().unwrap().id, "crowbaros:ask"))
        .unwrap();
}

#[gpui::test]
fn a_threads_open_action_follows_that_thread_through_a_rename_and_finish(cx: &mut TestAppContext) {
    for archived in [false, true] {
        let (model, handle, mut win) = opened(cx);
        model.update(cx, |m, _| {
            m.agent = agent::connected_controller();
            m.agent.handle_event(
                parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                    {"thread":"a","title":"First draft","state":"working","working":true}
                ]}))
                .unwrap(),
            );
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        win.simulate_input("@working");
        win.simulate_keystrokes("tab");
        win.run_until_parked();
        handle
            .read_with(cx, |v, _| assert_eq!(v.menu.as_ref().unwrap().name, "First draft"))
            .unwrap();
        model.update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                    {"thread":"b","title":"First draft","state":"working","working":true},
                    {"thread":"a","title":"Harbor schedule","state":"done","archived":archived}
                ]}))
                .unwrap(),
            );
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert_eq!(
            tree.find(Role::MenuItem, "Open thread in Agent").unwrap().disabled,
            archived
        );
        handle
            .read_with(cx, |v, _| {
                let sheet = v.menu.as_ref().unwrap();
                assert_eq!(
                    sheet.name,
                    if archived {
                        "Thread unavailable"
                    } else {
                        "Harbor schedule"
                    }
                );
            })
            .unwrap();
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert_eq!(m.agent.state().thread(), (!archived).then_some("a"));
            assert!(!m.agent.state().sending());
        });
    }
}

#[gpui::test]
fn a_launcher_result_only_says_done_when_the_thread_finished(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| m.agent = agent::connected_controller());
    win.simulate_resize(gpui::size(gpui::px(320.), gpui::px(200.)));
    win.simulate_input("@harbor");
    for (state, queued, label) in [
        ("failed", false, "Failed"),
        ("interrupted", false, "Interrupted"),
        ("stopped", false, "Stopped"),
        ("done", true, "Queued"),
        ("done", false, "Done"),
        ("idle", false, "Idle"),
    ] {
        model.update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                    {"thread":"a","title":"Harbor","state":state,"queued":queued}
                ]}))
                .unwrap(),
            );
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        win.run_until_parked();
        assert!(
            crowbar_ui::assert_window_tree(&mut win)
                .find(Role::Status, label)
                .is_some(),
            "{state} {label}"
        );
        handle
            .read_with(cx, |v, _| {
                let item = v.selected_item().unwrap();
                assert_eq!(item.kind.label(), label);
                assert!(item.aliases.contains(&label.to_lowercase()));
                assert_eq!(item.aliases.contains("done"), label == "Done");
                assert_eq!(item.title, "Harbor");
            })
            .unwrap();
    }
}

#[gpui::test]
fn active_and_recent_threads_follow_live_activity_and_offer_no_archived_rows(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = agent::connected_controller();
        m.agent.handle_event(
            parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                {"thread":"a","title":"Design review","harness_name":"Example","state":"done"},
                {"thread":"b","title":"Meeting notes","archived":true}
            ]}))
            .unwrap(),
        );
    });
    win.simulate_resize(gpui::size(gpui::px(213.), gpui::px(133.)));
    for (working, waiting, ask, label) in [
        (true, false, false, "Working"),
        (true, true, false, "Waiting for you"),
        (false, true, true, "Ask pending"),
        (false, false, false, "Done"),
    ] {
        let ids = |included| if included { vec!["a".to_string()] } else { vec![] };
        model.update(cx, |m, _| {
            m.agent.handle_event(AgentEvent::Activity {
                working: ids(working),
                waiting: ids(waiting),
            });
            m.agent.handle_intent(AgentIntent::AsksWaiting(ids(ask)));
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        win.simulate_keystrokes("ctrl-a backspace");
        win.simulate_input("@example");
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Status, label).is_some(), "{label}");
        handle
            .read_with(cx, |v, _| {
                assert_eq!(v.matches.len(), 1);
                let row = v.selected_item().unwrap();
                assert_eq!(row.title, "Design review");
                assert_eq!(row.subtitle, "Agent · Example");
                assert!(row.aliases.contains(&label.to_lowercase()));
                assert_eq!(row.kind.label(), label);
                assert!(!v.items.iter().any(|i| i.title == "Meeting notes"));
            })
            .unwrap();
    }
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert_eq!(
        model
            .read_with(cx, |m, _| m.agent.state().thread().map(str::to_owned))
            .as_deref(),
        Some("a")
    );
}

#[test]
fn named_actions_review_the_project_folder_and_command_before_a_revision_bound_run() {
    use crowbar_protocol::lever::ProjectSummary;
    let platform = gpui_platform::current_platform(true);
    let cx = &mut TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let tmp = tempfile::tempdir().unwrap();
    let (sender, service) = agent::transport::project_service(&tmp.path().join("lever"));
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent_tx = Some(sender);
        m.agent = agent::connected_controller();
        m.agent.handle_event(AgentEvent::Projects(
            vec![],
            ["one", "two"]
                .map(|id| ProjectSummary {
                    archive: None,
                    id: id.into(),
                    name: "Book".into(),
                    primary: "/work/book".into(),
                    folders: vec!["/work/art".into()],
                    folder_identities: Default::default(),
                    pinned: false,
                    icon: Default::default(),
                    start: Default::default(),
                })
                .into(),
            None,
        ));
    });
    cx.update(|cx| crate::launcher::refresh_scripts(&model, true, cx));
    win.run_until_parked();
    win.simulate_input("@book build");
    win.run_until_parked();
    handle
        .read_with(cx, |v, _| {
            assert_eq!(v.matches.len(), 2);
            let first = v.selected_item().unwrap();
            assert_eq!(first.title, "Build PDF");
            assert_eq!(first.subtitle, "Book · /work/art");
        })
        .unwrap();
    win.simulate_keystrokes("down enter");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    for row in [
        "Project · Book",
        "Folder · /work/art",
        "Command · make book",
        "Run action",
    ] {
        assert!(tree.find(Role::MenuItem, row).is_some(), "{row}");
    }
    win.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.scripts.runs.is_empty()));
    let original = model.read_with(cx, |m, _| m.scripts.saved[1].clone());
    let command = format!("make {} --title 'résumé 第三版'", "long-target".repeat(20));
    model.update(cx, |m, _| {
        std::sync::Arc::make_mut(&mut m.scripts.saved[1]).command = command.clone();
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    win.simulate_keystrokes("tab");
    win.run_until_parked();
    win.simulate_resize(gpui::size(gpui::px(213.), gpui::px(133.)));
    win.run_until_parked();
    let lines = handle
        .read_with(cx, |v, _| {
            let menu = v.menu.as_ref().unwrap();
            assert_eq!(menu.selected, 0);
            (0..menu.matches.len())
                .map(|i| menu.action(i).unwrap().label().to_owned())
                .collect::<Vec<_>>()
        })
        .unwrap();
    let (run, details) = lines.split_last().unwrap();
    assert_eq!(run, "Run action");
    assert!(details.len() > 4);
    assert_eq!(
        details.concat(),
        format!("Project · BookFolder · /work/artCommand · {command}")
    );
    win.simulate_keystrokes("up enter");
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.scripts.runs.is_empty()));
    win.simulate_keystrokes("pageup");
    win.run_until_parked();
    let previous = super::control_center(&mut win, Role::Button, "Previous action");
    win.simulate_click(previous, Default::default());
    win.run_until_parked();
    let position = super::control_center(&mut win, Role::MenuItem, &details[0]);
    win.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Lines(gpui::point(0., -1000.)),
        ..Default::default()
    });
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::MenuItem, &details[2]).is_some());
    assert!(tree.find(Role::MenuItem, run).is_none());
    win.simulate_keystrokes("pageup pageup");
    win.run_until_parked();
    for label in details {
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::MenuItem, label).is_some(), "{label}");
        let frame = win.debug_bounds("Launcher action label").unwrap();
        let needed = win.update(|w, cx| {
            let mono = model.read(cx).palette().mono;
            let run = gpui::TextRun {
                font: mono.font(),
                len: label.len(),
                ..Default::default()
            };
            w.text_system()
                .shape_line(label.clone().into(), mono.px(12.5), &[run], None)
                .width()
        });
        assert!(needed <= frame.size.width, "{label:?} needs {needed:?} in {frame:?}");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert!(model.read_with(cx, |m, _| m.scripts.runs.is_empty()));
    }
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::MenuItem, run).is_some());
    model.update(cx, |m, _| m.scripts.saved[1] = original);
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "Action unavailable").is_some());
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.scripts.runs.is_empty()));
    win.simulate_keystrokes("escape");
    win.simulate_resize(gpui::size(gpui::px(800.), gpui::px(600.)));
    win.simulate_keystrokes("tab");
    win.run_until_parked();
    let actions = model.update(cx, |m, _| {
        let actions = m.scripts.saved.clone();
        assert!(m.scripts.refresh(true));
        actions
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    win.run_until_parked();
    let pending = crowbar_ui::assert_window_tree(&mut win);
    win.simulate_keystrokes("down down down enter");
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.scripts.runs.is_empty()));
    model.update(cx, |m, _| assert!(m.scripts.receive(Some(actions))));
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    win.run_until_parked();
    handle
        .read_with(cx, |view, _| {
            assert_eq!(view.selected_item().unwrap().id, "crowbaros:project-action/two/make");
        })
        .unwrap();
    assert!(pending.find(Role::Status, "Checking action…").is_some());
    let ready = crowbar_ui::assert_window_tree(&mut win);
    assert!(ready.find(Role::Status, "Review before running").is_some());
    let (events, replies) = crate::events::channel();
    model.update(cx, |m, _| m.tx = events);
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.scripts.runs[0].active()));
    service.join().unwrap();
    model.read_with(cx, |m, _| {
        assert_eq!(m.scripts.status(&m.scripts.saved[1]), Some("Starting"));
    });
    win.simulate_keystrokes("ctrl-a backspace");
    win.simulate_input(">screenshot");
    win.run_until_parked();
    handle
        .read_with(cx, |v, _| assert_eq!(v.selected_item().unwrap().title, "Screenshot"))
        .unwrap();
    let event = replies.recv_blocking().unwrap();
    cx.update(|cx| crate::handle_events(&model, vec![event], cx));
    model.read_with(cx, |m, _| {
        assert!(!m.scripts.runs[0].active());
        assert_eq!(m.scripts.status(&m.scripts.saved[1]), Some("Succeeded"));
        assert_eq!(
            m.launcher_history.usage.entries()[0].id,
            "crowbaros:project-action/two/make"
        );
        assert!(!m.agent.state().sending());
    });
    win.simulate_keystrokes("ctrl-a backspace");
    win.simulate_input("@book build");
    win.simulate_keystrokes("tab up");
    win.run_until_parked();
    let ready = crowbar_ui::assert_window_tree(&mut win);
    assert!(!ready.find(Role::MenuItem, run).unwrap().disabled);
    model.update(cx, |m, _| assert!(m.scripts.refresh(false)));
    cx.update(|cx| {
        let removed = crate::events::Event::Agent(Box::new(AgentEvent::Projects(vec![], Vec::new(), None)));
        crate::handle_events(&model, vec![removed], cx);
    });
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "Action unavailable").is_some());
    assert!(tree.find(Role::MenuItem, run).unwrap().disabled);
    handle
        .read_with(cx, |view, _| {
            let menu = view.menu.as_ref().unwrap();
            assert_eq!(menu.action(menu.selected).unwrap().label(), run);
        })
        .unwrap();
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.scripts.loading && m.agent.project().saved.is_empty());
        assert!(!m.scripts.runs[0].active());
        assert_eq!(m.scripts.status(&m.scripts.saved[1]), Some("Succeeded"));
    });
}
