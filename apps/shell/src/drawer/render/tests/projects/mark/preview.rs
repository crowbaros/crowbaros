// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::types::AgentCommand;

fn resize_layer(win: &mut VisualTestContext) {
    win.run_until_parked();
    let wanted = win.update(|w, _| w.bounds().size);
    win.simulate_resize(wanted);
    win.run_until_parked();
}

fn hover(win: &mut VisualTestContext, waiting: bool) -> Point<Pixels> {
    let point = mark(win, waiting);
    hover_at(win, point);
    point
}

fn hover_at(win: &mut VisualTestContext, point: Point<Pixels>) {
    win.simulate_mouse_move(point, None, Default::default());
    show_tip(win);
    resize_layer(win);
    win.simulate_mouse_move(point, None, Default::default());
    win.run_until_parked();
}

fn open_launcher(model: &Entity<Model>, cx: &mut TestAppContext) -> VisualTestContext {
    cx.update(|cx| crate::launcher::toggle(model.clone(), cx));
    let handle = model.read_with(cx, |m, _| m.launcher_window.unwrap());
    let mut launcher = VisualTestContext::from_window(handle, cx);
    launcher.simulate_resize(size(px(800.), px(600.)));
    launcher.run_until_parked();
    launcher.simulate_input(">agent activity");
    launcher.run_until_parked();
    launcher
}

fn hint(win: &mut VisualTestContext) -> String {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Status && node.description().is_some())
        .and_then(|(_, node)| node.description().map(str::to_owned))
        .unwrap_or_default()
}

fn assert_draft_parked(model: &Entity<Model>, cx: &TestAppContext) {
    model.read_with(cx, |m, _| {
        assert!(m.agent_window.is_none());
        assert!(!m.agent.opening_request());
        assert!(m.agent.state().thread().is_none());
        assert!(matches!(m.agent.unsent_drafts(), [draft] if draft.text == "Keep my notes"));
        assert!(!m.agent.state().hands_stopped());
    });
}

#[gpui::test]
fn machine_activity_from_the_mark_leaves_requests_and_the_open_draft_alone(cx: &mut TestAppContext) {
    for overlay in [true, false] {
        let (model, mut bar) = desktop(cx, overlay, 1);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| m.agent_tx = Some(tx));
        let point = hover(&mut bar, true);
        assert_eq!(hint(&mut bar), "Shift-click for Activity");
        assert!(commands.try_iter().next().is_none());
        bar.simulate_click(
            point,
            gpui::Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        bar.run_until_parked();
        let handle = model.read_with(cx, |m, _| m.agent_window.unwrap());
        let mut drawer = VisualTestContext::from_window(handle, cx);
        drawer.simulate_resize(size(px(428.), px(740.)));
        drawer.run_until_parked();
        assert!(has(&mut drawer, Role::Dialog, "Activity"));
        let read = commands
            .try_iter()
            .filter(|command| {
                matches!(
                    command,
                    AgentCommand::InspectActivity {
                        query: crowbar_protocol::lever::ActivityAction::Read,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(read, 1);
        model.read_with(cx, |m, _| {
            assert!(!m.agent.opening_request());
            assert!(!m.agent.state().hands_stopped());
            assert_eq!(m.agent.current_draft(), "Keep my notes");
        });
    }
}

#[gpui::test]
fn hovering_shows_only_counts_below_the_strip_without_moving_stop_or_opening_the_drawer(cx: &mut TestAppContext) {
    for overlay in [false, true] {
        for (count, label) in [
            (0, "1 working"),
            (1, "1 waiting · 1 working"),
            (2, "2 waiting · 1 working"),
        ] {
            let (model, mut win) = desktop(cx, overlay, count);
            let (tx, rx) = crate::agent::CommandSender::capture_commands();
            model.update(cx, |m, _| m.agent_tx = Some(tx));
            let strip = win.update(|w, _| w.viewport_size());
            let before = crowbar_ui::assert_window_tree(&mut win);
            let stop = before.find(Role::Button, "Stop").unwrap().bounds.unwrap();
            assert!(!has(&mut win, Role::Status, label));
            let point = hover(&mut win, count > 0);
            let (area, scale) = win.update(|w, _| (w.viewport_size(), f64::from(w.scale_factor())));
            let tree = crowbar_ui::assert_window_tree(&mut win);
            let summary = tree.find(Role::Status, label).expect("live counts").bounds.unwrap();
            assert!(summary.y0 >= f64::from(f32::from(strip.height)) * scale, "{summary:?}");
            assert!(summary.y1 <= f64::from(f32::from(area.height)) * scale, "{summary:?}");
            assert!(summary.x0 >= 0. && summary.x1 <= f64::from(f32::from(strip.width)) * scale);
            let pointer = f64::from(f32::from(point.x)) * scale;
            assert!(summary.x0 <= pointer && pointer <= summary.x1, "{summary:?} {pointer}");
            assert!(summary.x1 - summary.x0 <= 260. * scale, "{summary:?}");
            assert_eq!(tree.find(Role::Button, "Stop").unwrap().bounds.unwrap(), stop);
            assert_eq!(point, mark(&mut win, count > 0));
            let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
            for (_, node) in tree.nodes {
                let label = node.label().unwrap_or_default();
                assert!(
                    !["Books", "chapter", "Continue", "Keep my notes"]
                        .iter()
                        .any(|s| label.contains(s))
                );
            }
            win.simulate_mouse_move(gpui::point(px(1.), px(1.)), None, Default::default());
            resize_layer(&mut win);
            assert!(!has(&mut win, Role::Status, label));
            assert_eq!(win.update(|w, _| w.viewport_size()), strip);
            assert_draft_parked(&model, cx);
            assert!(rx.try_iter().next().is_none());
        }
    }
}

#[gpui::test]
fn preview_counts_two_held_groups_and_one_private_request_once_each_on_the_same_thread(cx: &mut TestAppContext) {
    let (model, mut win) = desktop(cx, false, 0);
    let (tx, rx) = crate::agent::CommandSender::capture_commands();
    model.update(cx, |m, _| m.agent_tx = Some(tx));
    let mut row = decisions::holder();
    row["working"] = json!(true);
    row["waiting"] = json!(true);
    row["turns"] = json!(2);
    row["state"] = json!("working");
    row["pending"] = json!([{"link":{"thread":"reader","turn":2,"request":"card"},"title":"Protected title"}]);
    let items = row["decisions"].as_array_mut().unwrap();
    items.push(
        json!({"link":{"thread":"reader","turn":1,"target":{"kind":"review","group":"titles","revision":3}},
        "reason":"result-on-hold","origin":"delegate"}),
    );
    items.push(
        json!({"link":{"thread":"reader","turn":2,"target":{"kind":"request","id":"card"}},
        "reason":"private-input","origin":"delegate"}),
    );
    desktop_update(&model, cx, json!({"event":"threads","threads":[row]}));
    desktop_update(
        &model,
        cx,
        json!({"event":"activity","working":[],"waiting":["reader"]}),
    );
    win.run_until_parked();
    hover(&mut win, true);
    assert!(has(&mut win, Role::Status, "3 waiting"));
    let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
    for (_, node) in tree.nodes {
        for text in [node.label(), node.description()].into_iter().flatten() {
            assert!(
                !["Protected", "Private", "Check titles", "reader", "Music"]
                    .iter()
                    .any(|word| text.contains(word))
            );
        }
    }
    row["decisions"].as_array_mut().unwrap().remove(1);
    desktop_update(
        &model,
        cx,
        json!({"event":"thread-changes","threads":[row],"removed":[]}),
    );
    win.run_until_parked();
    assert!(has(&mut win, Role::Status, "2 waiting"));
    assert_eq!(hint(&mut win), "Click to refresh");
    assert_draft_parked(&model, cx);
    assert!(rx.try_iter().next().is_none());
}

#[gpui::test]
fn keyboard_preview_has_the_same_counts_and_escape_preserves_the_draft(cx: &mut TestAppContext) {
    let (model, _bar) = desktop(cx, false, 2);
    let mut launcher = open_launcher(&model, cx);
    for (width, height) in [(800., 600.), (320., 210.)] {
        launcher.simulate_resize(size(px(width), px(height)));
        launcher.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(&mut launcher).unwrap();
        assert!(tree.nodes.iter().any(|(_, n)| n.role() == Role::ListBoxOption
            && n.label() == Some("Agent Activity")
            && n.description() == Some("2 waiting · 1 working")));
        assert_draft_parked(&model, cx);
    }
    launcher.simulate_keystrokes("escape");
    launcher.run_until_parked();
    assert!(!launcher.update(|w, _| w.is_layer_mapped()));
    assert_draft_parked(&model, cx);
}

#[gpui::test]
fn a_withdrawal_while_previewing_cannot_redirect_a_choice_to_the_other_project(cx: &mut TestAppContext) {
    for keyboard in [false, true] {
        let (model, mut bar) = desktop(cx, false, 2);
        let mut launcher = keyboard.then(|| open_launcher(&model, cx));
        let point = (!keyboard).then(|| hover(&mut bar, true));
        desktop_update(
            &model,
            cx,
            json!({"event":"activity","working":["other"],"waiting":["second"]}),
        );
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        bar.run_until_parked();
        assert_draft_parked(&model, cx);
        if let Some(launcher) = &mut launcher {
            assert!(launcher.update(|w, _| w.is_layer_mapped()));
            launcher.simulate_keystrokes("enter");
            launcher.run_until_parked();
            assert!(launcher.update(|w, _| w.is_layer_mapped()));
        } else if let Some(point) = point {
            assert!(has(&mut bar, Role::Status, "1 waiting · 1 working"));
            assert_eq!(hint(&mut bar), "Click to refresh");
            bar.simulate_click(point, Default::default());
            bar.run_until_parked();
            assert_draft_parked(&model, cx);
            assert_eq!(hint(&mut bar), "Shift-click for Activity");
            bar.simulate_click(point, Default::default());
            bar.run_until_parked();
            assert!(model.read_with(cx, |m, _| m.agent_window.is_some()));
            continue;
        }
        assert_draft_parked(&model, cx);
    }
}

fn right_edge(win: &mut VisualTestContext) -> Point<Pixels> {
    let center = mark(win, false);
    let scale = win.update(|w, _| w.scale_factor());
    let tree = crowbar_ui::assert_window_tree(win);
    let bounds = tree.find(Role::Button, "Open working threads").unwrap().bounds.unwrap();
    let half = px((bounds.x1 - bounds.x0) as f32 / scale / 2.);
    gpui::point(center.x + half - px(3.), center.y)
}

#[gpui::test]
fn the_summary_leaves_when_the_last_work_finishes_even_if_the_pointer_stays(cx: &mut TestAppContext) {
    for overlay in [false, true] {
        for edge in [false, true] {
            let (model, mut win) = desktop(cx, overlay, 0);
            let strip = win.update(|w, _| w.viewport_size());
            let point = if edge {
                right_edge(&mut win)
            } else {
                mark(&mut win, false)
            };
            hover_at(&mut win, point);
            assert!(has(&mut win, Role::Status, "1 working"));
            finish_work(&model, cx, "done", false);
            resize_layer(&mut win);
            for label in ["Activity changed", "1 working"] {
                assert!(!has(&mut win, Role::Status, label), "{overlay} {edge} {label}");
            }
            assert_eq!(win.update(|w, _| w.viewport_size()), strip);
            assert!(model.read_with(cx, |m, _| m.agent_window.is_none()));
        }
    }
}

#[gpui::test]
fn work_that_changes_during_a_press_refreshes_the_summary_and_the_next_click_opens(cx: &mut TestAppContext) {
    let (model, mut bar) = desktop(cx, false, 2);
    let point = hover(&mut bar, true);
    bar.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
    desktop_update(
        &model,
        cx,
        json!({"event":"activity","working":["other"],"waiting":["second"]}),
    );
    bar.run_until_parked();
    assert_eq!(hint(&mut bar), "Click to refresh");
    bar.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
    bar.run_until_parked();
    assert_draft_parked(&model, cx);
    assert_eq!(hint(&mut bar), "Shift-click for Activity");
    bar.simulate_click(point, Default::default());
    bar.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.agent_window.is_some()));
}

#[gpui::test]
fn a_stale_activity_row_says_that_the_activity_changed(cx: &mut TestAppContext) {
    let (model, _bar) = desktop(cx, false, 2);
    let mut launcher = open_launcher(&model, cx);
    model.update(cx, |m, _| {
        let update = json!({"event":"activity","working":["other"],"waiting":["second"]});
        m.agent.handle_event(parse_agent_event(&update).unwrap());
    });
    launcher.simulate_keystrokes("enter");
    launcher.run_until_parked();
    assert!(has(&mut launcher, Role::Alert, "Activity changed. Choose it again."));
    assert_draft_parked(&model, cx);
}

#[gpui::test]
fn opening_the_drawer_or_locking_takes_the_summary_away(cx: &mut TestAppContext) {
    for lock in [false, true] {
        let (model, mut bar) = desktop(cx, false, 2);
        let strip = bar.update(|w, _| w.viewport_size());
        let point = hover(&mut bar, true);
        assert!(has(&mut bar, Role::Status, "2 waiting · 1 working"));
        if lock {
            let mut launcher = open_launcher(&model, cx);
            model.update(cx, |m, _| m.snapshot.locked = true);
            cx.update(|cx| {
                crate::launcher::refresh_entries(&model, cx);
                cx.refresh_windows();
            });
            launcher.run_until_parked();
            let tree = crowbar_ui::capture_window_tree(&mut launcher).unwrap();
            assert!(!tree.nodes.iter().any(|(_, n)| n.label() == Some("Agent Activity")));
        } else {
            bar.simulate_click(point, Default::default());
            bar.run_until_parked();
            assert!(model.read_with(cx, |m, _| m.agent_window.is_some()));
        }
        resize_layer(&mut bar);
        assert!(!has(&mut bar, Role::Status, "2 waiting · 1 working"), "{lock}");
        assert_eq!(bar.update(|w, _| w.viewport_size()), strip);
    }
}

#[gpui::test]
fn a_thread_waiting_on_a_protected_ask_is_counted_once_per_ask(cx: &mut TestAppContext) {
    let (model, mut bar) = desktop(cx, false, 0);
    model.update(cx, |m, cx| {
        m.agent.handle_intent(AgentIntent::AsksWaiting(vec!["other".into()]));
        cx.refresh_windows();
    });
    hover(&mut bar, true);
    assert!(has(&mut bar, Role::Status, "1 waiting"));
    model.update(cx, |m, cx| {
        m.agent
            .handle_intent(AgentIntent::AsksWaiting(vec!["other".into(), "other".into()]));
        cx.refresh_windows();
    });
    bar.run_until_parked();
    assert!(has(&mut bar, Role::Status, "2 waiting"));
    assert_eq!(hint(&mut bar), "Click to refresh");
}

#[gpui::test]
fn a_request_leaving_the_activity_feed_is_unavailable_even_before_the_next_listing(cx: &mut TestAppContext) {
    for opening in [false, true] {
        let (model, mut bar) = desktop(cx, false, 2);
        let point = mark(&mut bar, true);
        bar.simulate_click(point, Default::default());
        bar.run_until_parked();
        let handle = model.read_with(cx, |m, _| m.agent_window.unwrap());
        let view = handle
            .downcast::<AgentSurface>()
            .unwrap()
            .update(cx, |_, _, cx| cx.entity())
            .unwrap();
        let mut drawer = VisualTestContext::from_window(handle, cx);
        drawer.simulate_resize(size(px(428.), px(800.)));
        drawer.run_until_parked();
        if opening {
            drawer.simulate_keystrokes("home enter");
            assert!(model.read_with(cx, |m, _| m.agent.opening_request()));
        }
        deliver(
            &view,
            &mut drawer,
            json!({"event":"activity","working":["other"],"waiting":["second"]}),
        );
        drawer.simulate_keystrokes("home enter");
        assert!(!model.read_with(cx, |m, _| m.agent.opening_request()));
        deliver(&view, &mut drawer, request_source("child"));
        assert!(model.read_with(cx, |m, _| m.agent.state().thread().is_none()));
        drawer.simulate_keystrokes("escape");
        drawer.simulate_input(" here");
        assert_eq!(
            model.read_with(cx, |m, _| m.agent.current_draft().to_owned()),
            "Keep my notes here"
        );
    }
}

#[gpui::test]
fn choose_and_answer_the_child_with_the_matching_id_then_resume_the_previous_draft(cx: &mut TestAppContext) {
    for keyboard in [false, true] {
        let (model, mut bar) = desktop(cx, !keyboard, 2);
        let (tx, rx) = crate::agent::CommandSender::capture_commands();
        model.update(cx, |m, _| m.agent_tx = Some(tx));
        if keyboard {
            let mut launcher = open_launcher(&model, cx);
            assert_draft_parked(&model, cx);
            launcher.simulate_keystrokes("enter");
        } else {
            let point = hover(&mut bar, true);
            assert_draft_parked(&model, cx);
            bar.simulate_click(point, Default::default());
        }
        bar.run_until_parked();
        let handle = model.read_with(cx, |m, _| m.agent_window.unwrap());
        let view = handle
            .downcast::<AgentSurface>()
            .unwrap()
            .update(cx, |_, _, cx| cx.entity())
            .unwrap();
        let mut drawer = VisualTestContext::from_window(handle, cx);
        drawer.simulate_resize(size(px(428.), px(800.)));
        drawer.run_until_parked();
        assert!(has(
            &mut drawer,
            Role::Button,
            "Continue child?, work/Books · Parent of review › Review chapter · Turn 1"
        ));
        assert!(has(
            &mut drawer,
            Role::Button,
            "Continue second?, other/Books · Second project · Turn 1"
        ));
        assert!(!model.read_with(cx, |m, _| m.agent.opening_request()));
        if keyboard {
            drawer.simulate_keystrokes("down up enter");
        } else {
            click_drawer_control(&view, &mut drawer, "waiting:child:1:request:same");
        }
        let links: Vec<_> = rx
            .try_iter()
            .filter_map(|cmd| match cmd {
                AgentCommand::OpenRequest(link) => Some(link),
                _ => None,
            })
            .collect();
        assert!(
            matches!(links.as_slice(), [link] if link.thread == "child" && link.turn == 1 && link.request == "same" && !link.share)
        );
        deliver(&view, &mut drawer, request_source("second"));
        assert!(model.read_with(cx, |m, _| m.agent.opening_request()
            && m.agent.state().thread().is_none()));
        deliver(&view, &mut drawer, request_source("child"));
        assert_eq!(
            model.read_with(cx, |m, _| m.agent.pending_question().unwrap().thread),
            "child"
        );
        drawer.simulate_input("Chapter two");
        drawer.simulate_keystrokes("enter");
        drawer.run_until_parked();
        let sent: Vec<_> = rx
            .try_iter()
            .filter(|cmd| {
                matches!(
                    cmd,
                    AgentCommand::AnswerQuestion { .. } | AgentCommand::Answer { .. } | AgentCommand::Send { .. }
                )
            })
            .collect();
        assert!(
            matches!(sent.as_slice(), [AgentCommand::AnswerQuestion {thread, request, responses}] if thread == "child" && request == "same" && responses["part"] == "Chapter two")
        );
        deliver(
            &view,
            &mut drawer,
            json!({"event":"request","thread":"child","turn":1,"request":"same","kind":"question","state":"answered","questions":[{"id":"part","prompt":"Which part?"}],"responses":{"part":"Chapter two"}}),
        );
        drawer.simulate_keystrokes("alt-left");
        drawer.simulate_input(" here");
        model.read_with(cx, |m, _| {
            assert!(m.agent.state().thread().is_none());
            assert!(!m.agent.state().list_view());
            assert!(!m.agent.visiting_activity());
            assert_eq!(m.agent.current_draft(), "Keep my notes here");
        });
    }
}
