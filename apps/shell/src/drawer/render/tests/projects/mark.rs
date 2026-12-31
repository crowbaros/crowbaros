// SPDX-License-Identifier: MIT
mod preview;

use super::*;
use crate::{chrome::Bar, drawer::effects::MarkOverlay, model::Model};
use gpui::{AppContext, DisplayId, Pixels, Point, WindowOptions};

fn desktop(cx: &mut TestAppContext, overlay: bool, requests: usize) -> (Entity<Model>, VisualTestContext) {
    bind(cx);
    cx.update(crowbar_ui::load_fonts);
    let model = new_thread_before_inventory(cx);
    model.update(cx, |m, _| {
        m.snapshot.connected = true;
        m.displays = vec!["Virtual-1".into()];
        m.agent.handle_intent(AgentIntent::DraftChanged("Keep my notes".into()));
        m.agent.handle_intent(AgentIntent::DrawerClosed);
        m.agent.handle_event(parse_agent_event(&projects()).unwrap());
        m.agent
            .handle_event(parse_agent_event(&waiting_threads(requests > 1, requests > 0)).unwrap());
        m.agent.handle_event(AgentEvent::Activity {
            working: vec!["other".into()],
            waiting: ["second", "child"]
                .into_iter()
                .take(requests)
                .map(str::to_owned)
                .collect(),
        });
    });
    let display = DisplayId::new(if overlay { 2 } else { 7 });
    if cx.update(|cx| cx.find_display(display).is_none()) {
        cx.simulate_display_added(display, None);
    }
    let options = WindowOptions {
        display_id: Some(display),
        ..Default::default()
    };
    let (handle, width, height) = if overlay {
        let handle = cx.update(|cx| {
            cx.open_window(options, |w, cx| cx.new(|cx| MarkOverlay::new(model.clone(), w, cx)))
                .unwrap()
        });
        model.update(cx, |m, _| m.mark_overlay = Some((*handle, "Virtual-2".into())));
        (*handle, 248., 28.)
    } else {
        let handle = cx.update(|cx| {
            cx.open_window(options, |_, cx| cx.new(|_| Bar { model: model.clone() }))
                .unwrap()
        });
        (*handle, 1280., 24.)
    };
    let win = VisualTestContext::from_window(handle, cx);
    win.simulate_resize(size(px(width), px(height)));
    win.run_until_parked();
    (model, win)
}

fn mark(win: &mut VisualTestContext, waiting: bool) -> Point<Pixels> {
    let label = if waiting {
        "Open waiting requests"
    } else {
        "Open working threads"
    };
    let scale = win.update(|w, _| w.scale_factor());
    let report = crowbar_ui::assert_window_tree(win);
    let control = report
        .find(Role::Button, label)
        .unwrap_or_else(|| panic!("Missing {label}"));
    let stop = report.find(Role::Button, "Stop").unwrap();
    assert!(control.bounds.unwrap().x1 < stop.bounds.unwrap().x0);
    control.center_logical(scale).unwrap()
}

fn finish_work(
    model: &Entity<Model>,
    cx: &mut TestAppContext,
    outcome: &str,
    several: bool,
) -> Vec<crate::agent::AgentEffect> {
    model.update(cx, |m, cx| {
        let mut listing = waiting_threads(false, several);
        listing["threads"][0]["unread"] = json!(true);
        listing["threads"][0]["state"] = json!("done");
        listing["threads"][0]["turns"] = json!(5);
        m.agent.handle_event(parse_agent_event(&listing).unwrap());
        m.agent.handle_event(AgentEvent::Activity {
            working: vec![],
            waiting: vec![],
        });
        listing["finished"] = json!(true);
        listing["threads"][3] = json!({"thread":"other","title":"Other work","turns":1,"state":outcome,"unread":true});
        if several {
            listing["threads"][2] = json!({"thread":"second","project":"two","title":"Second project",
                "turns":1,"state":"failed","unread":true});
        }
        let effects = m.agent.handle_event(parse_agent_event(&listing).unwrap());
        cx.refresh_windows();
        effects
    })
}

#[gpui::test]
fn the_finished_mark_refreshes_when_the_result_follows_the_activity_event(cx: &mut TestAppContext) {
    let (model, _bar) = desktop(cx, false, 0);
    let effects = finish_work(&model, cx, "done", false);
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, crate::agent::AgentEffect::RefreshWindows))
    );
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, crate::agent::AgentEffect::NotifyMarkOverlay))
    );
}

fn click_result(win: &mut VisualTestContext, name: &str) {
    win.run_until_parked();
    let scale = win.update(|w, _| w.scale_factor());
    let report = crowbar_ui::assert_window_tree(win);
    let target = report.find(Role::Button, name).expect("finished work is reachable");
    assert!(report.find(Role::Button, "Stop").is_none());
    win.simulate_click(target.center_logical(scale).unwrap(), Default::default());
    win.run_until_parked();
}

#[gpui::test]
fn the_finished_mark_visits_the_new_result_and_leaves_old_unread_work_alone(cx: &mut TestAppContext) {
    for overlay in [false, true] {
        for (outcome, label) in [
            ("done", "Done"),
            ("failed", "Failed"),
            ("stopped", "Stopped"),
            ("interrupted", "Review"),
        ] {
            let (model, mut bar) = desktop(cx, overlay, 0);
            let display = bar.update(|w, cx| w.display(cx).unwrap().id());
            finish_work(&model, cx, outcome, false);
            bar.run_until_parked();
            assert!(has(&mut bar, Role::Label, label));
            click_result(&mut bar, "Open finished thread");
            let handle = model.read_with(cx, |m, _| {
                assert_eq!(m.agent.state().thread(), Some("other"));
                assert_eq!(m.agent.state().mark(), crate::agent::Mark::Idle);
                assert!(
                    m.agent
                        .state()
                        .threads()
                        .iter()
                        .any(|r| r.thread == "parent" && r.unread)
                );
                assert!(!m.agent.state().hands_stopped());
                m.agent_window.unwrap()
            });
            handle
                .update(cx, |_, w, cx| assert_eq!(w.display(cx).unwrap().id(), display))
                .unwrap();
        }
    }
}

#[gpui::test]
fn the_finished_mark_keeps_results_with_their_turns_and_escape_restores_typing(cx: &mut TestAppContext) {
    for cancel in [true, false] {
        let (model, mut bar) = desktop(cx, false, 1);
        finish_work(&model, cx, "done", true);
        click_result(&mut bar, "Choose a finished thread");
        let handle = model.read_with(cx, |m, _| m.agent_window.unwrap());
        let view = handle
            .downcast::<AgentSurface>()
            .unwrap()
            .update(cx, |_, _, cx| cx.entity())
            .unwrap();
        let mut drawer = VisualTestContext::from_window(handle, cx);
        drawer.simulate_resize(size(px(428.), px(800.)));
        drawer.run_until_parked();
        assert!(has(&mut drawer, Role::Dialog, "Finished threads"));
        assert!(has(&mut drawer, Role::Button, "Second project, other/Books · Failed"));
        assert!(has(&mut drawer, Role::Button, "Other work, No project · Done"));
        assert!(control_bounds(&view, &mut drawer, "finished:parent").is_none());
        deliver(
            &view,
            &mut drawer,
            json!({"event":"thread-changes","removed":[],"threads":[
                {"thread":"second","title":"Second project","project":"two","state":"done","turns":2,"unread":true}
            ]}),
        );
        drawer.simulate_keystrokes("enter");
        assert!(has(&mut drawer, Role::Dialog, "Finished threads"));
        assert!(model.read_with(cx, |m, _| m.agent.state().thread().is_none()));
        if cancel {
            drawer.simulate_keystrokes("escape");
            drawer.simulate_input(" here");
            assert_eq!(
                model.read_with(cx, |m, _| m.agent.current_draft().to_owned()),
                "Keep my notes here"
            );
        } else {
            drawer.simulate_keystrokes("down enter");
            assert!(model.read_with(cx, |m, _| m.agent.state().thread() == Some("other")));
        }
    }
}

fn desktop_update(model: &Entity<Model>, cx: &mut TestAppContext, value: Value) {
    model.update(cx, |m, cx| {
        m.agent.handle_event(parse_agent_event(&value).unwrap());
        cx.refresh_windows();
    });
}

#[gpui::test]
fn cancelling_at_permission_never_looks_like_consent_while_the_harness_stops(cx: &mut TestAppContext) {
    for overlay in [false, true] {
        let (model, mut bar) = desktop(cx, overlay, 0);
        desktop_update(
            &model,
            cx,
            json!({"event":"threads","threads":[
                {"thread":"other","title":"Other work","turns":1,"working":true,"waiting":true,
                 "pending":[{"link":{"thread":"other","turn":1,"request":"command"},"title":"Check the beacon"}]}
            ]}),
        );
        desktop_update(
            &model,
            cx,
            json!({"event":"activity","working":["other"],"waiting":["other"]}),
        );
        bar.run_until_parked();
        let old = mark(&mut bar, true);
        let stop = |cx: &mut TestAppContext| {
            model.update(cx, |m, cx| {
                let effects = m.agent.handle_intent(AgentIntent::StopAllFromMark);
                assert!(effects.contains(&crate::agent::AgentEffect::StopAgentHands));
                cx.refresh_windows();
            });
        };
        bar.simulate_mouse_down(old, gpui::MouseButton::Left, Default::default());
        stop(cx);
        bar.run_until_parked();
        assert!(has(&mut bar, Role::Status, "Agent stopping"));
        desktop_update(&model, cx, json!({"event":"activity","working":["other"],"waiting":[]}));
        bar.run_until_parked();
        bar.simulate_mouse_up(old, gpui::MouseButton::Left, Default::default());
        bar.run_until_parked();
        assert!(has(&mut bar, Role::Status, "Agent stopping"));
        assert!(!has(&mut bar, Role::Button, "Open working threads"));
        assert!(has(&mut bar, Role::Button, "Stop"));
        assert!(model.read_with(cx, |m, _| m.agent_window.is_none()));
        stop(cx);
        desktop_update(&model, cx, json!({"event":"activity","working":[],"waiting":[]}));
        desktop_update(
            &model,
            cx,
            json!({"event":"thread-changes","removed":[],"finished":true,"threads":[
                {"thread":"other","title":"Other work","turns":1,"state":"stopped","unread":true}
            ]}),
        );
        bar.run_until_parked();
        assert!(has(&mut bar, Role::Label, "Stopped"));
        assert!(!has(&mut bar, Role::Button, "Stop"));
        desktop_update(&model, cx, json!({"event":"activity","working":["other"],"waiting":[]}));
        bar.run_until_parked();
        assert!(has(&mut bar, Role::Status, "Agent working"));
        assert!(!has(&mut bar, Role::Status, "Agent stopping"));
        desktop_update(
            &model,
            cx,
            json!({"event":"thread-changes","removed":[],"threads":[
                {"thread":"other","title":"Other work","turns":2,"working":true}
            ]}),
        );
        bar.run_until_parked();
        mark(&mut bar, false);
        assert!(model.read_with(cx, |m, _| m.agent.state().hands_stopped()));
    }
}

#[gpui::test]
fn stopping_yields_to_new_turns_and_system_questions(cx: &mut TestAppContext) {
    for update in [
        json!({"event":"activity","working":["other","child"],"waiting":[]}),
        json!({"event":"thread-changes","removed":[],"threads":[
            {"thread":"other","turns":2,"working":true}
        ]}),
    ] {
        let (model, mut bar) = desktop(cx, false, 0);
        model.update(cx, |m, cx| {
            m.agent.handle_intent(AgentIntent::StopAllFromCompositor);
            cx.refresh_windows();
        });
        bar.run_until_parked();
        assert!(has(&mut bar, Role::Status, "Agent stopping"));
        for waiting in [true, false] {
            model.update(cx, |m, cx| {
                m.agent.handle_intent(AgentIntent::AsksWaiting(if waiting {
                    vec!["other".into()]
                } else {
                    vec![]
                }));
                cx.refresh_windows();
            });
            bar.run_until_parked();
            assert_eq!(has(&mut bar, Role::Button, "Open waiting requests"), waiting);
            assert_eq!(has(&mut bar, Role::Status, "Agent stopping"), !waiting);
        }
        model.update(cx, |m, cx| {
            let effects = m.agent.handle_event(parse_agent_event(&update).unwrap());
            assert!(effects.contains(&crate::agent::AgentEffect::RefreshWindows));
            assert!(effects.contains(&crate::agent::AgentEffect::NotifyMarkOverlay));
            cx.refresh_windows();
        });
        bar.run_until_parked();
        let expected = if update["event"] == "activity" {
            assert!(has(&mut bar, Role::Status, "Agent working"));
            assert!(!has(&mut bar, Role::Button, "Open working threads"));
            desktop_update(
                &model,
                cx,
                json!({"event":"thread-changes","removed":[],"threads":[
                    {"thread":"child","title":"Review chapter","turns":1,"working":true}
                ]}),
            );
            bar.run_until_parked();
            "child"
        } else {
            "other"
        };
        let point = mark(&mut bar, false);
        bar.simulate_click(point, Default::default());
        bar.run_until_parked();
        assert_eq!(
            model
                .read_with(cx, |m, _| m.agent.state().thread().map(str::to_owned))
                .as_deref(),
            Some(expected)
        );
    }
}

#[gpui::test]
fn stopping_updates_both_marks_as_window_use_ends_before_the_question_is_withdrawn(cx: &mut TestAppContext) {
    let (model, mut bar) = desktop(cx, false, 1);
    model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::StopAllFromMark));
    for using in [true, false] {
        model.update(cx, |m, cx| {
            let active_uses = if using {
                vec![crate::compositor::ActiveWindowUse {
                    thread: "other".into(),
                    window: "0x1".into(),
                }]
            } else {
                vec![]
            };
            let effects = m.agent.handle_intent(AgentIntent::SharesState {
                active_uses,
                active_streams: vec![],
                allowances: vec![],
                stopped: !using,
            });
            assert!(effects.contains(&crate::agent::AgentEffect::RefreshWindows));
            assert!(effects.contains(&crate::agent::AgentEffect::NotifyMarkOverlay));
            cx.refresh_windows();
        });
        bar.run_until_parked();
        assert_eq!(has(&mut bar, Role::Status, "Agent stopping"), !using);
        assert_eq!(has(&mut bar, Role::Button, "Open waiting requests"), using);
    }
}

fn captured_reads(model: &Entity<Model>, cx: &mut TestAppContext, thread: &str) -> impl Fn() -> Vec<String> + use<> {
    let (tx, rx) = crate::agent::CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent
            .handle_intent(AgentIntent::Action(crate::agent::ThreadAction::Open(thread.into())));
        m.agent.handle_event(
            parse_agent_event(&json!({"reply":"resumed","thread":thread,
                "turns":[{"turn":1,"state":"done","message":"Check the beacon","answer":"Ready."}]}))
            .unwrap(),
        );
        assert_eq!(m.agent.render_snapshot().looked_at.as_deref(), Some(thread));
        m.agent_tx = Some(tx);
    });
    move || {
        rx.try_iter()
            .filter_map(|command| match command {
                crate::agent::types::AgentCommand::MarkUnread { thread, unread: false } => Some(thread),
                _ => None,
            })
            .collect()
    }
}

#[gpui::test]
fn a_result_chooser_keeps_both_threads_unread_until_a_thread_is_in_front(cx: &mut TestAppContext) {
    for action in ["escape", "end enter", "home enter", "close"] {
        let (model, mut bar) = desktop(cx, true, 1);
        let read = captured_reads(&model, cx, "other");
        finish_work(&model, cx, "done", true);
        click_result(&mut bar, "Choose a finished thread");
        let handle = model.read_with(cx, |m, _| m.agent_window.unwrap());
        let view = handle
            .downcast::<AgentSurface>()
            .unwrap()
            .update(cx, |_, _, cx| cx.entity())
            .unwrap();
        let mut drawer = VisualTestContext::from_window(handle, cx);
        drawer.simulate_resize(size(px(428.), px(800.)));
        drawer.run_until_parked();
        assert!(has(&mut drawer, Role::Dialog, "Finished threads"));
        assert_eq!(read(), Vec::<String>::new());
        drawer.simulate_keystrokes("end home");
        deliver(
            &view,
            &mut drawer,
            json!({"event":"thread-changes","removed":[],"threads":[
                {"thread":"other","title":"Other work","state":"done","turns":1,"unread":true}
            ]}),
        );
        assert!(read().is_empty());
        assert!(model.read_with(cx, |m, _| m.agent.render_snapshot().looked_at.is_none()));
        if action == "close" {
            cx.update(|cx| crate::drawer::put_agent_surface_away(&model, cx));
            assert!(read().is_empty());
            cx.update(|cx| crate::drawer::toggle_from_bar(&model, 1280., None, cx));
            assert_eq!(read(), ["other"]);
            continue;
        }
        drawer.simulate_keystrokes(action);
        drawer.run_until_parked();
        if action == "home enter" {
            assert!(read().is_empty());
            deliver(
                &view,
                &mut drawer,
                json!({"reply":"resumed","thread":"second",
                "turns":[{"turn":1,"state":"done","message":"Any tide?","answer":"Low."}]}),
            );
            assert_eq!(read(), ["second"]);
        } else {
            assert_eq!(read(), ["other"]);
        }
        assert!(!has(&mut drawer, Role::Dialog, "Finished threads"));
    }
}

#[gpui::test]
fn a_desktop_request_or_project_leaves_the_previous_reply_unread_while_covered(cx: &mut TestAppContext) {
    for request in [true, false] {
        let (model, mut bar) = desktop(cx, false, 1);
        let read = captured_reads(&model, cx, "parent");
        let mut threads = waiting_threads(false, true);
        threads["threads"][0]["unread"] = json!(true);
        desktop_update(&model, cx, threads.clone());
        if request {
            let point = mark(&mut bar, true);
            bar.simulate_click(point, Default::default());
            bar.run_until_parked();
        } else {
            assert!(bar.update(|w, cx| crate::drawer::open_from_launcher(
                &model,
                crate::agent::ThreadAction::InspectProject("one".into()),
                w,
                cx
            )));
        }
        let handle = model.read_with(cx, |m, _| m.agent_window.unwrap());
        let view = handle
            .downcast::<AgentSurface>()
            .unwrap()
            .update(cx, |_, _, cx| cx.entity())
            .unwrap();
        let mut drawer = VisualTestContext::from_window(handle, cx);
        drawer.simulate_resize(size(px(428.), px(800.)));
        drawer.run_until_parked();
        deliver(&view, &mut drawer, threads);
        assert_eq!(read(), Vec::<String>::new(), "request {request}");
        assert!(model.read_with(cx, |m, _| m.agent.render_snapshot().looked_at.is_none()));
        if request {
            assert!(model.read_with(cx, |m, _| m.agent.opening_request()));
            deliver(&view, &mut drawer, request_source("second"));
            assert!(model.read_with(cx, |m, _| m.agent.state().thread() == Some("second")));
            assert!(read().is_empty());
        } else {
            assert!(model.read_with(cx, |m, _| m.agent.project_form_open()));
            drawer.simulate_keystrokes("escape");
            drawer.run_until_parked();
            assert_eq!(read(), ["parent"]);
        }
    }
}

#[gpui::test]
fn a_desktop_shortcut_reads_only_the_thread_it_actually_opens(cx: &mut TestAppContext) {
    for shortcut in ["result", "target", "same"] {
        let (model, mut bar) = desktop(cx, false, 0);
        let previous = if shortcut == "same" { "other" } else { "parent" };
        let read = captured_reads(&model, cx, previous);
        finish_work(&model, cx, "done", false);
        if shortcut == "target" {
            cx.update(|cx| {
                crate::drawer::open_to_target(&model, Some("other".into()), "Virtual-1".into(), 1280., None, cx);
            });
        } else {
            click_result(&mut bar, "Open finished thread");
        }
        let handle = model.read_with(cx, |m, _| m.agent_window.unwrap());
        let view = handle
            .downcast::<AgentSurface>()
            .unwrap()
            .update(cx, |_, _, cx| cx.entity())
            .unwrap();
        let mut drawer = VisualTestContext::from_window(handle, cx);
        drawer.simulate_resize(size(px(428.), px(800.)));
        drawer.run_until_parked();
        assert!(model.read_with(cx, |m, _| m.agent.state().thread() == Some("other")));
        if previous != "other" {
            assert_eq!(read(), Vec::<String>::new(), "{shortcut}");
            deliver(
                &view,
                &mut drawer,
                json!({"reply":"resumed","thread":"other",
                "turns":[{"turn":1,"state":"done","message":"Check the beacon","answer":"Ready."}]}),
            );
        }
        assert_eq!(read(), ["other"], "{shortcut}");
    }
}

#[gpui::test]
fn a_held_click_on_a_finished_mark_cannot_open_a_replacement(cx: &mut TestAppContext) {
    for (turn, refresh) in [(1, true), (2, true), (2, false)] {
        let (model, mut bar) = desktop(cx, false, 0);
        finish_work(&model, cx, "done", false);
        bar.run_until_parked();
        let scale = bar.update(|w, _| w.scale_factor());
        let point = crowbar_ui::assert_window_tree(&mut bar)
            .find(Role::Button, "Open finished thread")
            .unwrap()
            .center_logical(scale)
            .unwrap();
        bar.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
        model.update(cx, |m, cx| {
            let change = json!({"event":"thread-changes","finished":true,"removed":[],"threads":[
                {"thread":"other","title":"Other work","state":"failed","turns":turn,"unread":true}
            ]});
            m.agent.handle_event(parse_agent_event(&change).unwrap());
            if refresh {
                cx.refresh_windows();
            }
        });
        bar.run_until_parked();
        bar.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
        bar.run_until_parked();
        assert!(model.read_with(cx, |m, _| m.agent_window.is_none()));
        cx.update(gpui::App::refresh_windows);
        bar.run_until_parked();
        assert!(has(&mut bar, Role::Label, "Failed"));
        click_result(&mut bar, "Open finished thread");
        assert!(model.read_with(cx, |m, _| m.agent.state().thread() == Some("other")));
    }
}

#[gpui::test]
fn a_missing_final_summary_cannot_leave_the_previous_result_unreachable(cx: &mut TestAppContext) {
    for last in [
        json!({"event":"thread-changes","removed":["other"],"threads":[]}),
        json!({"event":"deleted","thread":"other"}),
        json!({"event":"archived","thread":"other","archived":true}),
        json!({"event":"thread-changes","removed":[],"threads":[
            {"thread":"other","title":"Other work","state":"stopped","archived":true}
        ]}),
    ] {
        let (model, mut bar) = desktop(cx, false, 1);
        desktop_update(&model, cx, json!({"event":"activity","working":["other"],"waiting":[]}));
        desktop_update(
            &model,
            cx,
            json!({"event":"thread-changes","finished":true,"removed":[],"threads":[
                {"thread":"second","title":"Second project","state":"failed","turns":1,"unread":true}
            ]}),
        );
        desktop_update(&model, cx, json!({"event":"activity","working":[],"waiting":[]}));
        bar.run_until_parked();
        assert!(!has(&mut bar, Role::Button, "Open finished thread"));
        model.update(cx, |m, cx| {
            let effects = m.agent.handle_event(parse_agent_event(&last).unwrap());
            assert!(effects.contains(&crate::agent::AgentEffect::RefreshWindows));
            assert!(effects.contains(&crate::agent::AgentEffect::NotifyMarkOverlay));
            cx.refresh_windows();
        });
        bar.run_until_parked();
        assert!(has(&mut bar, Role::Label, "Failed"));
        click_result(&mut bar, "Open finished thread");
        assert!(model.read_with(cx, |m, _| m.agent.state().thread() == Some("second")));
    }
}

#[gpui::test]
fn an_archived_thread_behind_the_drawer_does_not_hide_another_threads_result(cx: &mut TestAppContext) {
    let (model, mut bar) = desktop(cx, false, 1);
    let read = captured_reads(&model, cx, "other");
    finish_work(&model, cx, "stopped", true);
    bar.run_until_parked();
    assert!(has(&mut bar, Role::Button, "Choose a finished thread"));
    desktop_update(&model, cx, json!({"event":"archived","thread":"other","archived":true}));
    bar.run_until_parked();
    assert!(has(&mut bar, Role::Label, "Failed"));
    click_result(&mut bar, "Open finished thread");
    assert!(model.read_with(cx, |m, _| m.agent.state().thread() == Some("second")));
    assert!(read().is_empty());
}

#[gpui::test]
fn archiving_or_deleting_a_result_retires_its_shortcut_immediately(cx: &mut TestAppContext) {
    for event in [
        json!({"event":"deleted","thread":"other"}),
        json!({"event":"archived","thread":"other","archived":true}),
    ] {
        let (model, mut bar) = desktop(cx, false, 0);
        finish_work(&model, cx, "stopped", false);
        bar.run_until_parked();
        assert!(has(&mut bar, Role::Button, "Open finished thread"));
        desktop_update(&model, cx, event);
        bar.run_until_parked();
        assert!(model.read_with(cx, |m, _| m.agent.state().mark() == crate::agent::Mark::Idle));
        assert!(!has(&mut bar, Role::Button, "Open finished thread"));
    }
}

#[gpui::test]
fn a_held_click_on_the_desktop_cannot_follow_activity_to_a_different_owner(cx: &mut TestAppContext) {
    for (waiting, refresh) in [(true, true), (false, true), (true, false), (false, false)] {
        let (model, mut bar) = desktop(cx, false, usize::from(waiting));
        let point = mark(&mut bar, waiting);
        bar.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
        model.update(cx, |m, cx| {
            let mut list = waiting_threads(waiting, false);
            list["threads"][1]["working"] = json!(true);
            list["threads"][3]["working"] = json!(false);
            m.agent.handle_event(parse_agent_event(&list).unwrap());
            m.agent.handle_event(AgentEvent::Activity {
                working: vec!["child".into()],
                waiting: if waiting { vec!["child".into()] } else { vec![] },
            });
            if refresh {
                cx.refresh_windows();
            }
        });
        bar.run_until_parked();
        bar.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
        bar.run_until_parked();
        assert!(
            model.read_with(cx, |m, _| m.agent_window.is_none()),
            "waiting {waiting} refreshed {refresh}"
        );
        cx.update(gpui::App::refresh_windows);
        bar.run_until_parked();
        let fresh = mark(&mut bar, waiting);
        bar.simulate_click(fresh, Default::default());
        bar.run_until_parked();
        model.read_with(cx, |m, _| {
            assert!(m.agent_window.is_some());
            if waiting {
                assert!(m.agent.opening_request());
            } else {
                assert_eq!(m.agent.state().thread(), Some("child"));
            }
        });
    }
}

#[gpui::test]
fn a_live_desktop_shortcut_waits_for_the_owners_summary(cx: &mut TestAppContext) {
    let (model, mut bar) = desktop(cx, true, 0);
    desktop_update(
        &model,
        cx,
        json!({"event":"activity","working":["incoming"],"waiting":[]}),
    );
    bar.run_until_parked();
    assert!(has(&mut bar, Role::Status, "Agent working"));
    assert!(has(&mut bar, Role::Button, "Stop"));
    assert!(!has(&mut bar, Role::Button, "Open working threads"));
    model.update(cx, |m, cx| {
        let event = json!({"event":"thread-changes","removed":[],"threads":[
            {"thread":"incoming","title":"The beacon","turns":1,"working":true}
        ]});
        let effects = m.agent.handle_event(parse_agent_event(&event).unwrap());
        assert!(effects.contains(&crate::agent::AgentEffect::RefreshWindows));
        assert!(effects.contains(&crate::agent::AgentEffect::NotifyMarkOverlay));
        cx.refresh_windows();
    });
    bar.run_until_parked();
    let point = mark(&mut bar, false);
    bar.simulate_click(point, Default::default());
    bar.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.agent.state().thread() == Some("incoming")));
}

#[gpui::test]
fn the_last_finished_mark_waits_for_the_last_summary_and_drops_withdrawn_results(cx: &mut TestAppContext) {
    let (model, mut bar) = desktop(cx, false, 1);
    desktop_update(&model, cx, json!({"event":"activity","working":["other"],"waiting":[]}));
    desktop_update(
        &model,
        cx,
        json!({"event":"thread-changes","finished":true,"removed":[],"threads":[
            {"thread":"second","title":"Second project","state":"failed","turns":1,"unread":true}
        ]}),
    );
    desktop_update(&model, cx, json!({"event":"activity","working":[],"waiting":[]}));
    bar.run_until_parked();
    assert!(!has(&mut bar, Role::Button, "Open finished thread"));
    assert!(!has(&mut bar, Role::Label, "Done"));
    desktop_update(
        &model,
        cx,
        json!({"event":"thread-changes","finished":true,"removed":[],"threads":[
            {"thread":"other","title":"Other work","state":"done","turns":1,"unread":true}
        ]}),
    );
    bar.run_until_parked();
    assert!(has(&mut bar, Role::Button, "Choose a finished thread"));
    assert!(has(&mut bar, Role::Label, "Results"));
    desktop_update(
        &model,
        cx,
        json!({"event":"thread-changes","removed":["other"],"threads":[]}),
    );
    bar.run_until_parked();
    assert!(has(&mut bar, Role::Button, "Open finished thread"));
    assert!(has(&mut bar, Role::Label, "Failed"));
    desktop_update(
        &model,
        cx,
        json!({"event":"thread-changes","removed":[],"threads":[
            {"thread":"second","title":"Second project","state":"failed","turns":1,"unread":true,"archived":true}
        ]}),
    );
    bar.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.agent.state().mark() == crate::agent::Mark::Idle));
}

#[gpui::test]
fn the_activity_mark_opens_the_matching_work_without_stopping_or_answering_it(cx: &mut TestAppContext) {
    for overlay in [false, true] {
        for requests in 0..=2 {
            let (model, mut bar) = desktop(cx, overlay, requests);
            let display = bar.update(|w, cx| w.display(cx).unwrap().id());
            let point = mark(&mut bar, requests > 0);
            assert!(model.read_with(cx, |m, _| m.agent_window.is_none()));
            bar.simulate_mouse_move(point, None, Default::default());
            bar.simulate_click(point, Default::default());
            bar.run_until_parked();
            let handle = model.read_with(cx, |m, _| m.agent_window.unwrap());
            let surface = handle.downcast::<AgentSurface>().unwrap();
            let expected = if overlay { "Virtual-2" } else { "Virtual-1" };
            surface
                .update(cx, |v, window, cx| {
                    assert_eq!(v.output, expected);
                    assert_eq!(window.display(cx).unwrap().id(), display);
                })
                .unwrap();
            let mut drawer = VisualTestContext::from_window(handle, cx);
            drawer.simulate_resize(size(px(428.), px(800.)));
            drawer.run_until_parked();
            model.read_with(cx, |m, _| {
                assert!(!m.agent.state().hands_stopped());
                assert_eq!(m.agent.opening_request(), requests == 1);
                if requests == 0 {
                    assert_eq!(m.agent.state().thread(), Some("other"));
                } else {
                    assert_eq!(m.agent.current_draft(), "Keep my notes");
                }
            });
            if requests == 2 {
                assert!(has(
                    &mut drawer,
                    Role::Button,
                    "Continue second?, other/Books · Second project · Turn 1"
                ));
                drawer.simulate_keystrokes("escape");
                drawer.simulate_input(" here");
                assert_eq!(
                    model.read_with(cx, |m, _| m.agent.current_draft().to_owned()),
                    "Keep my notes here"
                );
            }
        }
    }
}

#[gpui::test]
fn opening_activity_does_not_paint_the_previous_list_before_the_destination(cx: &mut TestAppContext) {
    for requests in 0..=2 {
        let (model, _bar) = desktop(cx, false, requests);
        model.update(cx, |m, _| {
            m.drawer_place.popped = true;
            m.agent.handle_intent(AgentIntent::DrawerOpened);
            m.agent
                .handle_intent(AgentIntent::Action(crate::agent::ThreadAction::List));
            m.agent.handle_intent(AgentIntent::DrawerClosed);
            assert!(m.agent.state().list_view());
        });
        cx.update(|cx| {
            let mark = model.read(cx).agent.state().mark();
            crate::drawer::open_from_mark(&model, mark, "Virtual-1".into(), 1280., None, false, cx);
            let m = model.read(cx);
            assert!(m.agent.drawer_up());
            let surface = m.agent_window.unwrap().downcast::<AgentSurface>().unwrap();
            surface
                .update(cx, |v, w, _| {
                    assert!(w.viewport_size().height > px(300.));
                    let visible = v.frame.borrow();
                    assert!(
                        !visible
                            .controls
                            .iter()
                            .any(|(id, _, _)| id.starts_with("project-heading:")),
                        "The list was painted before {mark:?} opened with {requests} waiting"
                    );
                })
                .unwrap();
        });
    }
}

#[gpui::test]
fn the_agent_button_opens_the_drawer_on_the_bars_own_display(cx: &mut TestAppContext) {
    let (model, mut bar) = desktop(cx, false, 0);
    let (scale, display) = bar.update(|w, cx| (w.scale_factor(), w.display(cx).unwrap().id()));
    let point = crowbar_ui::assert_window_tree(&mut bar)
        .find(Role::Button, "Agent")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    bar.simulate_click(point, Default::default());
    bar.run_until_parked();
    let surface = model.read_with(cx, |m, _| m.agent_window.unwrap());
    let drawer = surface.downcast::<AgentSurface>().unwrap();
    drawer
        .update(cx, |_, w, cx| assert_eq!(w.display(cx).unwrap().id(), display))
        .unwrap();
}

#[gpui::test]
fn the_mark_never_visits_a_request_that_has_left_the_activity_feed(cx: &mut TestAppContext) {
    for pending in [vec![], vec!["replacement".to_owned()]] {
        let (model, mut bar) = desktop(cx, false, 1);
        let point = mark(&mut bar, true);
        bar.simulate_mouse_move(point, None, Default::default());
        model.update(cx, |m, _| {
            m.agent.handle_event(AgentEvent::Activity {
                working: vec![],
                waiting: pending.clone(),
            });
        });
        bar.simulate_click(point, Default::default());
        bar.run_until_parked();
        model.read_with(cx, |m, _| {
            assert!(!m.agent.opening_request(), "{pending:?}");
            assert!(!m.agent.state().hands_stopped());
            if pending.is_empty() {
                assert!(m.agent_window.is_none());
            }
        });
    }
}

#[gpui::test]
fn a_desktop_request_never_routes_past_the_systems_own_question(cx: &mut TestAppContext) {
    let (model, mut bar) = desktop(cx, false, 1);
    model.update(cx, |m, _| {
        m.agent.handle_intent(AgentIntent::AsksWaiting(vec!["other".into()]));
    });
    let point = mark(&mut bar, true);
    bar.simulate_click(point, Default::default());
    bar.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.agent_window.is_some());
        assert!(!m.agent.opening_request());
        assert_eq!(m.agent.state().ask_threads(), ["other"]);
        assert_eq!(m.agent.current_draft(), "Keep my notes");
    });
}

#[gpui::test]
fn the_activity_mark_keeps_a_project_form_and_its_keyboard_intact(cx: &mut TestAppContext) {
    let (model, mut bar) = desktop(cx, false, 1);
    cx.update(|cx| crate::drawer::open_to_target(&model, None, "Virtual-1".into(), 1280., None, cx));
    let handle = model.read_with(cx, |m, _| m.agent_window.unwrap());
    let mut drawer = VisualTestContext::from_window(handle, cx);
    drawer.simulate_resize(size(px(428.), px(800.)));
    drawer.run_until_parked();
    drawer.simulate_keystrokes("ctrl-p");
    assert!(has(&mut drawer, Role::Dialog, "Projects"));
    let point = mark(&mut bar, true);
    bar.simulate_click(point, Default::default());
    bar.run_until_parked();
    assert!(has(&mut drawer, Role::Dialog, "Projects"));
    assert!(!model.read_with(cx, |m, _| m.agent.opening_request()));
    drawer.simulate_keystrokes("escape");
    bar.simulate_click(point, Default::default());
    bar.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.agent.opening_request()));
}

#[gpui::test]
fn concurrent_work_opens_the_live_chooser_and_ignores_stale_list_entries(cx: &mut TestAppContext) {
    let (model, mut bar) = desktop(cx, false, 0);
    model.update(cx, |m, cx| {
        let mut threads = waiting_threads(false, false);
        for i in [1, 2] {
            threads["threads"][i]["working"] = json!(true);
        }
        m.agent.handle_event(parse_agent_event(&threads).unwrap());
        m.agent.handle_event(AgentEvent::Activity {
            working: vec!["child".into(), "second".into()],
            waiting: vec![],
        });
        cx.refresh_windows();
    });
    bar.run_until_parked();
    let point = mark(&mut bar, false);
    bar.simulate_click(point, Default::default());
    bar.run_until_parked();
    let handle = model.read_with(cx, |m, _| m.agent_window.unwrap());
    let mut drawer = VisualTestContext::from_window(handle, cx);
    drawer.simulate_resize(size(px(428.), px(800.)));
    drawer.run_until_parked();
    assert!(has(&mut drawer, Role::Dialog, "Working threads"));
    assert!(has(
        &mut drawer,
        Role::Button,
        "Review chapter, work/Books · Parent of review"
    ));
    assert!(has(&mut drawer, Role::Button, "Second project, other/Books"));
    assert!(!has(&mut drawer, Role::Button, "Other work, No project"));
    drawer.simulate_keystrokes("end enter");
    assert!(model.read_with(cx, |m, _| m.agent.state().thread() == Some("second")));
}

#[gpui::test]
fn the_working_mark_keeps_its_share_highlight_under_the_pointer(cx: &mut TestAppContext) {
    let (model, mut bar) = desktop(cx, false, 0);
    let accent = model.update(cx, |m, cx| {
        m.agent.handle_intent(AgentIntent::ShareTakeHighlight(true));
        cx.refresh_windows();
        m.palette().accent
    });
    for width in [1280., 360., 320., 213.] {
        bar.simulate_resize(size(px(width), px(24.)));
        bar.simulate_mouse_move(gpui::point(px(0.), px(0.)), None, Default::default());
        bar.run_until_parked();
        let center = mark(&mut bar, false);
        for hovered in [false, true] {
            if hovered {
                bar.simulate_mouse_move(center, None, Default::default());
                bar.run_until_parked();
            }
            let fill = bar.update(|w, _| {
                let scale = w.scale_factor();
                w.painted_quads()
                    .into_iter()
                    .find(|q| q.bounds.contains(&center.scale(scale)) && q.bounds.size.width <= px(72.).scale(scale))
                    .and_then(|q| q.background.as_solid())
            });
            assert_eq!(fill, Some(gpui::rgb(accent).into()), "width {width}, hovered {hovered}");
        }
    }
}

#[gpui::test]
fn the_fullscreen_mark_resizes_its_layer_when_the_text_size_changes(cx: &mut TestAppContext) {
    use crate::ui::text_sizes;

    let (model, _bar) = desktop(cx, false, 1);
    model.update(cx, |m, _| {
        m.snapshot.workspace = 1;
        m.snapshot.clients = vec![crate::compositor::Client {
            fullscreen: true,
            placement: Default::default(),
            address: "0x1".into(),
            output: "Virtual-2".into(),
            workspace: crate::compositor::Workspace { id: 1 },
            ..Default::default()
        }];
    });
    assert!(cx.update(|cx| crate::drawer::sync_mark_overlay(&model, cx)));
    let handle = model.read_with(cx, |m, _| m.mark_overlay.as_ref().unwrap().0);
    let mut overlay = VisualTestContext::from_window(handle, cx);
    let mut heights = Vec::new();
    for pixels in [13, 20, 11] {
        let p = text_sizes::set(&model, pixels, &mut overlay);
        overlay.update(|w, _| w.refresh());
        overlay.run_until_parked();
        let asked = overlay.update(|w, _| w.bounds().size);
        overlay.simulate_resize(asked);
        overlay.run_until_parked();
        let viewport = overlay.update(|w, _| w.viewport_size());
        let chips = crate::drawer::mark::chip_height(p);
        assert_eq!(viewport.height, chips + px(10.), "{pixels}");
        assert_eq!(viewport.width, p.grow(crate::drawer::MARK_OVERLAY_WIDTH), "{pixels}");
        heights.push(viewport.height);
    }
    assert!(heights[1] > heights[0] && heights[2] == heights[0], "{heights:?}");
}

#[gpui::test]
fn fullscreen_controls_follow_their_own_display_without_a_pointer_move(cx: &mut TestAppContext) {
    let (model, _bar) = desktop(cx, false, 1);
    model.update(cx, |m, _| {
        m.snapshot.workspace = 1;
        m.snapshot.clients = vec![crate::compositor::Client {
            fullscreen: true,
            placement: Default::default(),
            address: "0x1".into(),
            output: "Virtual-2".into(),
            workspace: crate::compositor::Workspace { id: 1 },
            ..Default::default()
        }];
    });
    assert!(cx.update(|cx| crate::drawer::sync_mark_overlay(&model, cx)));
    let handle = model.read_with(cx, |m, _| m.mark_overlay.as_ref().unwrap().0);
    let mut overlay = VisualTestContext::from_window(handle, cx);
    overlay.simulate_resize(size(px(248.), px(28.)));
    overlay.run_until_parked();
    let display = overlay.update(|w, cx| w.display(cx).unwrap().id());
    let stop = |cx: &TestAppContext| model.read_with(cx, |m, _| m.agent_view.lock().unwrap().mark_stop.clone());
    let initial = stop(cx).unwrap();
    let right = overlay.update(|w, cx| f32::from(w.display(cx).unwrap().bounds().size.width)) - initial.x;
    assert!((50.0..85.0).contains(&right));
    for width in [1024., 800., 1280.] {
        cx.simulate_display_geometry_change(
            display,
            gpui::Bounds::new(gpui::point(px(1280.), px(0.)), size(px(width), px(768.))),
            None,
        );
        overlay.run_until_parked();
        assert_eq!(stop(cx).unwrap().x, width - right);
    }
    cx.simulate_display_removed(display);
    overlay.run_until_parked();
    assert!(stop(cx).is_none());
    cx.simulate_display_added(display, None);
    overlay.run_until_parked();
    assert_eq!(stop(cx).unwrap().x, initial.x);
}
#[gpui::test]
fn visiting_work_from_the_desktop_gives_the_draft_back_with_one_key(cx: &mut TestAppContext) {
    for done in [false, true] {
        let (model, mut bar) = desktop(cx, false, 0);
        if done {
            finish_work(&model, cx, "done", false);
            click_result(&mut bar, "Open finished thread");
        } else {
            let point = mark(&mut bar, false);
            bar.simulate_click(point, Default::default());
            bar.run_until_parked();
        }
        let handle = model.read_with(cx, |m, _| m.agent_window.unwrap());
        let view = handle
            .downcast::<AgentSurface>()
            .unwrap()
            .update(cx, |_, _, cx| cx.entity())
            .unwrap();
        let mut drawer = VisualTestContext::from_window(handle, cx);
        drawer.simulate_resize(size(px(428.), px(800.)));
        let state = if done { "done" } else { "working" };
        deliver(
            &view,
            &mut drawer,
            json!({"reply":"resumed","thread":"other","title":"Other work","working":!done,
            "turns":[{"turn":1,"message":"Watch for a reply","answer":"Beacon","state":state}]}),
        );
        assert!(has(&mut drawer, Role::Button, "Back to where you left off"), "{state}");
        drawer.simulate_input("In the other thread");
        assert_eq!(
            model.read_with(cx, |m, _| m.agent.current_draft().to_owned()),
            "In the other thread"
        );
        if done {
            drawer.simulate_keystrokes("alt-left");
        } else {
            click_drawer_control(&view, &mut drawer, "request-back");
        }
        drawer.simulate_input(" here");
        model.read_with(cx, |m, _| {
            assert_eq!(m.agent.current_draft(), "Keep my notes here");
            assert!(m.agent.state().thread().is_none());
            assert!(!m.agent.state().list_view());
            assert!(!m.agent.visiting_activity());
            assert!(!m.agent.state().hands_stopped());
        });
    }
}

#[gpui::test]
fn one_finished_child_with_a_held_result_is_reachable_from_the_mark_without_a_stop(cx: &mut TestAppContext) {
    for overlay in [false, true] {
        let (model, mut bar) = desktop(cx, overlay, 0);
        desktop_update(&model, cx, json!({"event":"activity","working":[],"waiting":[]}));
        desktop_update(&model, cx, json!({"event":"threads","threads":[decisions::holder()]}));
        bar.run_until_parked();
        let summary = model.read_with(cx, |m, _| crate::drawer::mark::activity_summary(m));
        assert_eq!(summary.as_deref(), Some("1 waiting"));
        click_result(&mut bar, "Open waiting requests");
        let handle = model.read_with(cx, |m, _| {
            assert!(m.agent.opening_request());
            assert!(!m.agent.state().hands_stopped());
            m.agent_window.unwrap()
        });
        let view = handle
            .downcast::<AgentSurface>()
            .unwrap()
            .update(cx, |_, _, cx| cx.entity())
            .unwrap();
        let mut drawer = VisualTestContext::from_window(handle, cx);
        drawer.simulate_resize(size(px(428.), px(800.)));
        deliver(&view, &mut drawer, decisions::visit());
        assert_eq!(
            model
                .read_with(cx, |m, _| m.agent.state().thread().map(str::to_owned))
                .as_deref(),
            Some("reader")
        );
        deliver(
            &view,
            &mut drawer,
            json!({"event":"thread-changes","threads":[{"thread":"reader","state":"done"}],"removed":[]}),
        );
        assert!(
            model
                .read_with(cx, |m, _| crate::drawer::mark::activity_summary(m))
                .is_none()
        );
        drawer.simulate_keystrokes("alt-left");
        assert_eq!(
            model.read_with(cx, |m, _| m.agent.current_draft().to_owned()),
            "Keep my notes"
        );
    }
}
