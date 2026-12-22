use super::*;
use crate::agent;
use crowbar_protocol::lever::LEVER_SOCKET_ENV;
use std::{path::PathBuf, time::Instant};

const REPLY: &str = "search-message:timing-0000:turn-2-reply";
const OTHER: &str = "search-message:timing-0001:turn-1-reply";

#[test]
#[ignore = "Run with lab/void/search_timing.py and its isolated Lever fixture"]
fn input_to_visible_passage() {
    let socket = PathBuf::from(std::env::var_os(LEVER_SOCKET_ENV).unwrap());
    assert!(socket.ends_with("search-fixture"));
    let (events, rx) = crate::channel::channel();
    let (mut controller, tx) = agent::start_from_env(events);
    while controller.project().saved.is_empty() || controller.state().threads().is_empty() {
        let event = rx.recv_blocking().unwrap();
        assert!(!matches!(event, AgentEvent::Disconnected | AgentEvent::Error { .. }));
        controller.handle_event(event);
    }
    let count = controller.project().saved.len();
    let total = controller.state().threads().len();
    let turns = controller
        .state()
        .threads()
        .iter()
        .map(|thread| thread.turns)
        .sum::<u64>();
    assert!(matches!((count, total, turns), (2, 20, 179) | (30, 600, 759 | 9744)));
    assert!(controller.state().no_harness());
    assert!(!controller.state().harness_started());
    let project = controller
        .state()
        .threads()
        .iter()
        .find(|t| t.thread == "timing-0000")
        .unwrap()
        .project
        .clone()
        .unwrap();
    controller.handle_intent(AgentIntent::DrawerOpened);
    controller.handle_intent(AgentIntent::Action(ThreadAction::NewInProject(project)));
    controller.handle_intent(AgentIntent::DraftChanged(DRAFT.into()));
    let (mut cx, model) = super::super::super::large_text_drawer(drawer_test_model);
    bind(&mut cx);
    model.update(&mut cx, |m, _| {
        m.themes.as_mut().unwrap().active.text_size = super::super::super::text_size(14);
        m.agent = controller;
        m.agent_tx = tx;
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(860.)));
    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    win.simulate_keystrokes("ctrl-k");
    win.run_until_parked();
    let scale = win.update(|w, _| f64::from(w.scale_factor()));
    let mut no_match = Vec::new();
    for trial in 0..=20 {
        assert!(!has(win, Role::Status, "No matches on this machine"));
        let start = Instant::now();
        win.simulate_input("egret");
        let (elapsed, bounds) = loop {
            let event = rx.recv_blocking().unwrap();
            assert!(!matches!(event, AgentEvent::Disconnected | AgentEvent::Error { .. }));
            deliver_event(&view, win, event);
            let ready = start.elapsed().as_micros();
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            if let Some(bounds) = tree.nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::Status && node.label() == Some("No matches on this machine"))
                    .then(|| node.bounds())
                    .flatten()
            }) {
                break (ready, bounds);
            }
        };
        assert!(
            bounds.width() > 0.
                && bounds.height() > 0.
                && bounds.x0 >= 0.
                && bounds.y0 >= 0.
                && bounds.x1 <= 427. * scale
                && bounds.y1 <= 860. * scale,
            "{bounds:?} at scale {scale}"
        );
        assert!(control_bounds(&view, win, REPLY).is_none());
        assert_eq!(focused(win), "Find work or a command");
        if trial > 0 {
            no_match.push(elapsed);
        }
        win.simulate_keystrokes("ctrl-a backspace");
        win.run_until_parked();
    }
    let mut measured = [Vec::new(), Vec::new()];
    for (scope, samples) in measured.iter_mut().enumerate() {
        if scope == 1 {
            win.simulate_keystrokes("tab");
            win.run_until_parked();
        }
        for trial in 0..=20 {
            assert!(control_bounds(&view, win, REPLY).is_none());
            let start = Instant::now();
            win.simulate_input("heron");
            let (elapsed, bounds) = loop {
                let event = rx.recv_blocking().unwrap();
                assert!(!matches!(event, AgentEvent::Disconnected | AgentEvent::Error { .. }));
                deliver_event(&view, win, event);
                if let Some(bounds) = control_bounds(&view, win, REPLY) {
                    break (start.elapsed().as_micros(), bounds);
                }
            };
            assert!(
                bounds.top() >= px(0.)
                    && bounds.bottom() < px(860.)
                    && bounds.left() >= px(0.)
                    && bounds.right() <= px(427.)
            );
            assert_eq!(control_bounds(&view, win, OTHER).is_some(), scope == 0);
            assert_eq!(focused(win), "Find work or a command");
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let has_result = |excerpt: &str, title: &str, project: &str| {
                tree.nodes.iter().any(|(_, node)| {
                    node.role() == Role::MenuItem
                        && node.label().is_some_and(|text| {
                            text.contains(excerpt) && text.contains(title) && text.contains(project)
                        })
                })
            };
            assert!(has_result(EXCERPT, "Route notes 0000", "Workshop-01"));
            assert_eq!(
                has_result("Another blue heron.", "Route notes 0001", "Workshop-02"),
                scope == 0
            );
            if trial > 0 {
                samples.push(elapsed);
            }
            if trial < 20 || scope == 0 {
                win.simulate_keystrokes("ctrl-a backspace");
                win.run_until_parked();
            }
        }
    }
    win.simulate_keystrokes("enter");
    while view.read_with(win, |v, cx| {
        v.model
            .read(cx)
            .agent
            .state()
            .turns()
            .first()
            .is_none_or(|t| t.turn > 2)
    }) {
        deliver_event(&view, win, rx.recv_blocking().unwrap());
    }
    if turns == 9744 {
        passages::visible(&view, win, Some("search-passage-2"));
        assert!(has(win, Role::Label, "Match in the saved reply"));
    } else {
        old_visible(&view, win);
    }
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert!(selected(win).contains(EXCERPT));
    win.simulate_keystrokes("escape");
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert!(!agent.state().harness_started());
        assert_eq!(agent.current_draft(), DRAFT);
    });
    println!(
        "SEARCH_SAMPLES {}",
        json!({"projects":count, "threads":total, "turns":turns, "global_us":measured[0], "scoped_us":measured[1],
            "no_match_us":no_match})
    );
}
