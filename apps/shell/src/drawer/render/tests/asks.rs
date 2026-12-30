use super::child_drawer;
use crate::drawer::live_rows::NAME_AFTER;
use crate::{
    agent::{AgentIntent, wire::parse_agent_event},
    drawer::AgentSurface,
};
use gpui::{TestAppContext, px, size};
use serde_json::{Value, json};

fn check_request(cx: &mut TestAppContext, request: Value, actions: &[&str]) {
    let model = child_drawer(cx);
    let conversation_height = if request["kind"] == "question" { 20. } else { 44. };
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","working":true,
                "turns":[{"turn":1,"state":"working","message":"Check the changes","requests":[request]}]
            }))
            .unwrap(),
        );
        if m.agent.pending_question().is_some() {
            m.agent.handle_intent(AgentIntent::DraftChanged("Tomorrow".into()));
            m.agent
                .handle_intent(AgentIntent::QuestionAdvance { request: "ask".into() });
            assert_eq!(m.agent.pending_question().unwrap().question_index, 1);
        }
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    for (width, height) in [(360., 480.), (360., 720.), (427., 960.)] {
        win.simulate_resize(size(px(width), px(height)));
        for draft in [String::new(), "A line of the draft.\n".repeat(6)] {
            win.update(|_, cx| {
                view.read(cx)
                    .input
                    .clone()
                    .update(cx, |input, cx| input.set_text(draft, cx));
            });
            win.run_until_parked();
            view.read_with(win, |v, _| {
                let frame = v.frame.borrow();
                let area = frame.thread_area.unwrap();
                assert!(
                    area.size.height >= px(conversation_height),
                    "{area:?} in {width} × {height}"
                );
                let mut previous = None;
                for &id in actions {
                    let bounds = frame.controls.iter().find(|(name, _, _)| name == id).unwrap().1;
                    assert!(
                        bounds.left() >= px(0.)
                            && bounds.right() <= px(width)
                            && bounds.top() >= px(0.)
                            && bounds.bottom() <= px(height)
                            && bounds.size.height >= px(24.),
                        "{id} {bounds:?} in {width} × {height}"
                    );
                    if let Some(other) = previous {
                        assert!(!bounds.intersects(&other), "{id} {bounds:?} over {other:?}");
                    }
                    previous = Some(bounds);
                }
            });
        }
    }
}

#[gpui::test]
fn an_incoming_command_can_become_a_request_without_flashing_a_duplicate_row(cx: &mut TestAppContext) {
    use gpui::VisualTestContext;
    use std::time::Duration;
    let labels = |win: &mut VisualTestContext| {
        crowbar_ui::capture_window_tree(win)
            .unwrap()
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().map(str::to_owned))
            .collect::<Vec<_>>()
    };
    for outcome in ["request", "unconfirmed", "output", "done", "full-access"] {
        let model = child_drawer(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
        win.simulate_resize(size(px(428.), px(960.)));
        let deliver = |win: &mut VisualTestContext, event: Value| {
            model.update(win, |m, _| {
                m.agent.handle_event(parse_agent_event(&event).unwrap());
            });
            win.update(|w, _| w.refresh());
            win.run_until_parked();
        };
        let has = |win: &mut VisualTestContext, name: &str| {
            view.read_with(win, |v, _| {
                v.frame.borrow().controls.iter().any(|(id, _, _)| id == name)
            })
        };
        let mode = if outcome == "full-access" { outcome } else { "ask-first" };
        deliver(
            win,
            json!({
                "reply":"resumed","thread":"parent","working":true,"turns":[{
                    "turn":1,"state":"working","message":"Check the output","mode":mode,
                    "thoughts":[{"thought":"plan","text":"Following instructions","at":0,"order":1}]
                }]
            }),
        );
        let command = |title: &str, detail: &str, state: &str| {
            json!({
                "event":"act","thread":"parent","turn":1,"act":"a","kind":"command",
                "title":title,"state":state,"detail":detail,"at":0,"order":2
            })
        };
        let text = "printf HARBOR";
        deliver(win, command("shell", "", "working"));
        if outcome == "full-access" {
            assert!(!labels(win).iter().any(|l| l == "Running shell"));
            win.executor().advance_clock(NAME_AFTER);
            win.run_until_parked();
            assert!(labels(win).iter().any(|l| l == "Running shell"));
            continue;
        }
        for advance in [Duration::ZERO, NAME_AFTER / 2] {
            if !advance.is_zero() {
                win.executor().advance_clock(advance);
                deliver(win, command(text, text, "working"));
            }
            let shown = labels(win);
            assert!(!shown.iter().any(|l| l.contains("Command ·")), "{shown:?}");
            assert!(shown.iter().any(|l| l.starts_with("Working")));
            assert!(shown.iter().any(|l| l.contains("Following instructions")));
            assert!(has(win, "stop"));
        }
        match outcome {
            "request" => {
                deliver(
                    win,
                    json!({
                        "event":"request","thread":"parent","turn":1,"request":"ask","kind":"command","act":"a",
                        "title":"Run a command","detail":text,"state":"waiting",
                        "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
                    }),
                );
                assert!(has(win, "answer:ask:once"));
                assert!(labels(win).iter().any(|l| l.contains(text)));
                win.executor().advance_clock(NAME_AFTER);
                win.run_until_parked();
                let shown = labels(win);
                assert!(
                    !shown.iter().any(|l| l.contains("Command ·") || l.contains("Running")),
                    "{shown:?}"
                );
                assert!(has(win, "answer:ask:once"));
            }
            "unconfirmed" => {
                win.executor().advance_clock(NAME_AFTER);
                win.run_until_parked();
                assert!(labels(win).iter().any(|l| l == "Command · printf HARBOR"));
                assert!(has(win, "act:a"));
            }
            "output" => {
                deliver(win, command(text, "Live log", "working"));
                assert!(!has(win, "act:a"));
                win.executor().advance_clock(NAME_AFTER);
                win.run_until_parked();
                assert!(has(win, "act:a"));
                assert!(labels(win).iter().any(|l| l == "Command · printf HARBOR"));
            }
            _ => {
                assert_eq!(outcome, "done");
                deliver(win, command(text, "HARBOR", "done"));
                assert!(labels(win).iter().any(|l| l == "Ran 1 command"));
            }
        }
    }
}

#[gpui::test]
fn more_shell_starts_do_not_restart_the_preview_delay_or_resume_the_reply(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (_, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.simulate_resize(size(px(428.), px(960.)));
    let deliver = |win: &mut gpui::VisualTestContext, message: Value| {
        model.update(win, |m, _| m.agent.handle_event(parse_agent_event(&message).unwrap()));
        win.update(|w, _| w.refresh());
        win.run_until_parked();
    };
    deliver(
        win,
        json!({
            "reply":"resumed","thread":"parent","working":true,"turns":[{
                "turn":1,"state":"working","message":"Check the output","mode":"ask-first","answer":"Checking."
            }]
        }),
    );
    for id in 1..=4 {
        deliver(
            win,
            json!({
                "event":"act","thread":"parent","turn":1,"act":format!("p{id}"),"kind":"command",
                "title":"shell","state":"pending","at":9,"order":id
            }),
        );
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let labels: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
        assert!(labels.iter().any(|l| l.starts_with("Working")), "{id}: {labels:?}");
        assert_eq!(labels.contains(&"Preparing a command…"), id >= 3, "{id}: {labels:?}");
        win.executor().advance_clock(NAME_AFTER / 2);
        win.run_until_parked();
    }
}

#[gpui::test]
fn empty_shell_starts_have_one_live_status_and_leave_no_commands_in_history(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.simulate_resize(size(px(360.), px(720.)));
    for at in [None, Some(0)] {
        for (count, phase) in [
            (1, "preparing"),
            (2, "preparing"),
            (64, "preparing"),
            (681, "preparing"),
            (64, "request"),
            (64, "command"),
            (64, "answer"),
            (64, "failed"),
            (64, "stopped"),
        ] {
            let working = !matches!(phase, "failed" | "stopped");
            let acts = (0..count)
                .map(|id| {
                    json!({
                        "act":format!("p{id}"),"kind":"command","title":"shell","state":"pending","at":at
                    })
                })
                .collect::<Vec<_>>();
            let mut turn = json!({
                "turn":1,"message":"Check the output","mode":"ask-first","acts":acts,
                "state":if working {"working"} else {phase}
            });
            match phase {
                "request" => {
                    turn["requests"] = json!([{
                        "request":"ask","act":format!("p{}",count-1),"kind":"command","state":"waiting",
                        "title":"Run a command","detail":"printf HARBOR",
                        "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
                    }]);
                }
                "command" => {
                    turn["acts"][count - 1] = json!({
                        "act":"real","kind":"command","title":"printf HARBOR","detail":"HARBOR","state":"done","at":at
                    });
                }
                "failed" => {
                    turn["error"] = json!("Could not prepare the command.");
                    turn["retry"] = json!({});
                }
                "answer" => turn["answer"] = json!("Here is the answer."),
                _ => {}
            }
            model.update(win, |m, _| {
                m.agent.handle_event(
                    parse_agent_event(&json!({
                        "reply":"resumed","thread":"parent","working":working,"turns":[turn]
                    }))
                    .unwrap(),
                );
            });
            win.update(|w, _| w.refresh());
            win.run_until_parked();
            win.executor().advance_clock(NAME_AFTER);
            win.run_until_parked();
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let labels: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
            assert_eq!(
                labels.iter().filter(|&&l| l == "Preparing a command…").count(),
                usize::from(phase == "preparing"),
                "{phase}: {labels:?}"
            );
            assert!(
                !labels.iter().any(|l| l.contains("shell") || l.contains(" commands")),
                "{phase}: {labels:?}"
            );
            let has = |control: &str| {
                view.read_with(win, |v, _| {
                    v.frame.borrow().controls.iter().any(|(id, _, _)| id == control)
                })
            };
            assert_eq!(has("stop"), working);
            assert_eq!(has("answer:ask:once"), phase == "request");
            assert_eq!(has("burst:real"), phase == "command");
            assert_eq!(has("retry:1"), phase == "failed");
            if phase == "request" {
                assert!(labels.iter().any(|l| l.contains("printf HARBOR")));
            }
        }
    }
}

#[gpui::test]
fn a_command_before_its_permission_request_has_the_same_neutral_label_open_or_folded(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(420.), px(780.)));
    for (mode, state, title, detail) in [
        ("ask-first", "working", "printf HARBOR", "printf HARBOR"),
        ("ask-first", "working", "Running printf HARBOR", ""),
        ("full-access", "pending", "Run printf HARBOR", ""),
    ] {
        model.update(win, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":"parent","working":true,"turns":[{
                        "turn":1,"state":"working","message":"Check the result","mode":mode,
                        "acts":[{"act":"a","kind":"command","title":title,"detail":detail,"state":state,"at":0}]
                    }]
                }))
                .unwrap(),
            );
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        for open in [true, false] {
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let labels: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
            let line = labels.iter().find(|l| l.contains("printf HARBOR")).unwrap();
            assert!(line.ends_with("Command · printf HARBOR"), "{labels:?}");
            assert_eq!(line.starts_with("Working"), !open);
            assert!(
                !labels
                    .iter()
                    .any(|l| l.contains("Running") || l.contains("Waiting for output"))
            );
            view.read_with(win, |v, _| {
                let frame = v.frame.borrow();
                let has = |id| frame.controls.iter().any(|(key, _, _)| key == id);
                assert!(has("stop"));
                assert_eq!(has("act:a"), open && !detail.is_empty());
            });
            super::click_drawer_control(&view, win, "working-footer:1");
        }
    }
}

#[gpui::test]
fn command_details_are_available_before_an_approval_without_claiming_execution(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(420.), px(780.)));
    for (detail, separate) in [("tail -f build.log", false), ("First line\nSecond line", true)] {
        model.update(win, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":"parent","working":true,"turns":[{
                        "turn":1,"state":"working","message":"Watch the build","mode":"ask-first",
                        "acts":[{"act":"a","kind":"command","title":"Running tail -f build.log",
                            "detail":detail,"state":"working","at":0}]
                    }]
                }))
                .unwrap(),
            );
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        view.read_with(win, |v, _| {
            let frame = v.frame.borrow();
            let has = |id| frame.controls.iter().any(|(key, _, _)| key == id);
            assert_eq!(has("waits"), separate);
            assert_eq!(has("stop-wait-turn"), separate);
        });
        if separate {
            super::click_drawer_control(&view, win, "waits");
        }
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let labels: Vec<_> = tree
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or_else(|| n.value()))
            .collect();
        assert!(labels.contains(&"Command · tail -f build.log"), "{labels:?}");
        assert!(!labels.iter().any(|l| l.contains("Running")), "{labels:?}");
        if separate {
            assert!(
                tree.nodes
                    .iter()
                    .any(|(_, n)| n.label() == Some("Command details") && n.value() == Some(detail)),
                "{labels:?}"
            );
        }
    }
}

#[gpui::test]
fn reviewing_from_the_live_status_reveals_the_right_request_without_answering_it(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for (width, key, folded) in [
        (340., None, false),
        (427., Some("enter"), true),
        (960., Some("space"), false),
    ] {
        let model = child_drawer(cx);
        model.update(cx, |m, _| {
            let mut thread = monitoring_thread(json!([{
                "request":"ask","kind":"command","state":"waiting","title":"Run a command","detail":"printf HARBOR",
                "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
            }]));
            thread["turns"][0]["acts"] = json!([]);
            if key.is_some() {
                thread["turns"][0]["thoughts"] = json!([{"thought":"plan","text":"Checking the build","at":0}]);
            }
            m.agent.handle_event(parse_agent_event(&thread).unwrap());
            if folded {
                m.agent.handle_intent(AgentIntent::AskToggleCollapsed);
            }
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(840.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Next step");
        win.run_until_parked();
        let review = win
            .debug_bounds("review-request")
            .expect("Review beside the waiting status");
        let label = win.debug_bounds("turn-status-text").unwrap();
        assert!(review.left() >= label.right() && review.right() <= px(width));
        assert!((review.center().y - label.center().y).abs() <= px(1.));
        if let Some(key) = key {
            super::focus_button(win, "Review request");
            super::press_and_hold(win, key);
        } else {
            win.simulate_click(review.center(), Default::default());
            win.run_until_parked();
        }
        win.update(|w, cx| assert!(view.read(cx).decision_focus().unwrap().heading.is_focused(w)));
        model.read_with(win, |m, _| {
            assert!(!m.agent.pending_ask().unwrap().collapsed);
            assert!(m.agent.state().turns()[0].requests[0].sending.is_none());
            assert_eq!(m.agent.current_draft(), "Next step");
        });
    }
}

#[gpui::test]
fn a_press_on_review_cannot_follow_a_replaced_request(cx: &mut TestAppContext) {
    use gpui::{Focusable, MouseButton};
    cx.update(crate::ui::bind_keys);
    for next in ["ask", "other"] {
        let model = child_drawer(cx);
        let command = |id, detail| {
            let mut thread = monitoring_thread(json!([{
                "request":id,"kind":"command","state":"waiting","detail":detail,
                "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
            }]));
            thread["turns"][0]["acts"] = json!([]);
            parse_agent_event(&thread).unwrap()
        };
        model.update(cx, |m, _| {
            m.agent.handle_event(command("ask", "printf FIRST"));
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(840.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        let position = win.debug_bounds("review-request").unwrap().center();
        win.simulate_mouse_down(position, MouseButton::Left, Default::default());
        win.run_until_parked();
        model.update(win, |m, _| {
            m.agent.handle_event(command(next, "printf SECOND"));
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        win.simulate_mouse_up(position, MouseButton::Left, Default::default());
        win.run_until_parked();
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w), "{next}"));
        win.simulate_click(position, Default::default());
        win.run_until_parked();
        win.update(|w, cx| assert!(view.read(cx).decision_focus().unwrap().heading.is_focused(w)));
        model.read_with(win, |m, _| {
            let request = &m.agent.state().turns()[0].requests[0];
            assert_eq!(request.detail, "printf SECOND");
            assert!(request.sending.is_none());
        });
    }
}

#[gpui::test]
fn removing_the_review_button_keeps_the_keyboard_in_the_drawer(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for shrink in [false, true] {
        let model = child_drawer(cx);
        model.update(cx, |m, _| {
            let thread = monitoring_thread(json!([{
                "request":"ask","kind":"command","state":"waiting","detail":"printf FIRST",
                "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
            }]));
            m.agent.handle_event(parse_agent_event(&thread).unwrap());
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(840.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep this");
        win.run_until_parked();
        super::focus_button(win, "Review request");
        if shrink {
            win.simulate_resize(size(px(427.), px(480.)));
        } else {
            model.update(win, |m, _| {
                m.agent
                    .handle_event(parse_agent_event(&monitoring_thread(json!([]))).unwrap());
            });
            win.update(|w, _| w.refresh());
        }
        win.run_until_parked();
        assert!(win.debug_bounds("review-request").is_none());
        win.update(|w, cx| {
            let v = view.read(cx);
            if shrink {
                assert!(v.decision_focus().unwrap().heading.is_focused(w));
            } else {
                assert!(v.input.focus_handle(cx).is_focused(w));
            }
        });
        model.read_with(win, |m, _| assert_eq!(m.agent.current_draft(), "Keep this"));
    }
}

#[gpui::test]
fn the_live_line_keeps_its_place_when_a_command_arrives_without_a_thought(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (_, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(427.), px(960.)));
    let mut turn = json!({"turn":1,"state":"working","message":"Check changes","mode":"ask-first"});
    let mut previous = None;
    for label in ["Working…", "Waiting for permission"] {
        if previous.is_some() {
            turn["requests"] = json!([{
                "request":"ask","kind":"command","state":"waiting","title":"Run a command","detail":"git diff --stat",
                "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
            }]);
        }
        model.update(win, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":"parent","working":true,"turns":[turn]
                }))
                .unwrap(),
            );
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let status = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == gpui::Role::Status && n.label() == Some(label))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        let mark = win.debug_bounds("turn-status-mark").unwrap();
        let caption = win.debug_bounds("turn-status-text").unwrap();
        let gutter = win.debug_bounds("composer-surround").unwrap().left();
        assert!((mark.left() - gutter).abs() <= px(1.), "{label}: {mark:?} {gutter:?}");
        let position = (status.x0, status.y0, status.height(), mark.center(), caption.origin);
        assert_eq!(position, *previous.get_or_insert(position), "{label}");
    }
}

#[gpui::test]
fn progress_stays_beside_the_message_when_a_command_needs_permission(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.simulate_resize(size(px(428.), px(960.)));
    let mut turn = json!({
        "turn":1,"state":"working","message":"Show which files changed","mode":"ask-first",
        "thoughts":[{"thought":"plan","text":"Checking the changes","at":0,"order":1}],
        "acts":[{"act":"a","kind":"command","title":"git diff --stat","at":0,"order":2,"state":"working"}]
    });
    let mut top = None;
    for state in ["working", "waiting", "collapsed", "expanded"] {
        model.update(win, |m, _| {
            if matches!(state, "collapsed" | "expanded") {
                m.agent.handle_intent(AgentIntent::AskToggleCollapsed);
            } else {
                if state == "waiting" {
                    turn["requests"] = json!([{
                        "request":"ask","act":"a","kind":"command","state":"waiting",
                        "title":"Run a command","detail":"git diff --stat",
                        "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
                    }]);
                }
                m.agent.handle_event(
                    parse_agent_event(&json!({
                        "reply":"resumed","thread":"parent","working":true,"turns":[turn]
                    }))
                    .unwrap(),
                );
            }
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        view.read_with(win, |v, _| {
            let frame = v.frame.borrow();
            let get = |name| frame.controls.iter().find(|(id, _, _)| id == name).map(|(_, b, _)| *b);
            let progress = get("working-footer:1").unwrap();
            assert_eq!(progress.top(), *top.get_or_insert(progress.top()), "{state}");
            assert_eq!(
                get("answer:ask:once").is_some(),
                matches!(state, "waiting" | "expanded")
            );
        });
    }
}

#[gpui::test]
fn parallel_commands_keep_the_live_status_in_place_through_permission(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.simulate_resize(size(px(428.), px(960.)));
    let mut turn = json!({
        "turn":1,"state":"working","message":"Check the build","mode":"ask-first",
        "thoughts":[{"thought":"plan","text":"Preparing commands","at":0,"order":1}],
        "acts":[]
    });
    let mut top = None;
    for stage in ["thought", "first", "second", "asked", "folded", "revealed"] {
        model.update(win, |m, _| {
            if matches!(stage, "folded" | "revealed") {
                m.agent.handle_intent(AgentIntent::AskToggleCollapsed);
                return;
            }
            if matches!(stage, "first" | "second") {
                turn["acts"].as_array_mut().unwrap().push(json!({
                    "act":stage,"kind":"command","state":"working","title":"printf A","detail":"printf A",
                    "at":0,"order":if stage == "first" {2} else {3}
                }));
            }
            if stage == "asked" {
                turn["requests"] = json!([{
                    "request":"ask","act":"first","kind":"command","state":"waiting",
                    "title":"Run a command","detail":"printf A",
                    "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
                }]);
            }
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":"parent","working":true,"turns":[turn]
                }))
                .unwrap(),
            );
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        win.executor().advance_clock(NAME_AFTER);
        win.run_until_parked();
        view.read_with(win, |v, _| {
            let frame = v.frame.borrow();
            let get = |name| frame.controls.iter().find(|(id, _, _)| id == name).map(|(_, b, _)| *b);
            let progress = get("working-footer:1").unwrap();
            assert_eq!(progress.top(), *top.get_or_insert(progress.top()), "{stage}");
            assert_eq!(get("burst:first").is_some(), matches!(stage, "second" | "folded"));
            if let Some(first) = get("burst:first") {
                assert!(first.top() >= progress.bottom() && first.bottom() <= get("act:second").unwrap().top());
            }
        });
    }
}

#[gpui::test]
fn a_permission_for_an_earlier_command_leaves_other_work_in_place(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.simulate_resize(size(px(428.), px(960.)));
    for (at, detail, later) in [
        (Some(0), "printf A", "printf A"),
        (None, "", "printf B"),
        (Some(0), "Checking the working folder", "printf B"),
    ] {
        model.update(win, |m, _| {
            m.agent.handle_event(parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","working":true,"turns":[{
                    "turn":1,"state":"working","message":"Run two commands","mode":"ask-first",
                    "thoughts":[{"thought":"plan","text":"Preparing commands","at":at,"order":1}],
                    "acts":[
                        {"act":"a","kind":"command","state":"working","title":"printf A","detail":detail,"at":at,"order":2},
                        {"act":"b","kind":"command","state":"working","title":later,"detail":later,"at":at,"order":3}
                    ],
                    "requests":[{"request":"ask","act":"a","kind":"command","state":"waiting",
                        "title":"Run a command","detail":"printf A",
                        "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}]
                }]
            })).unwrap());
        });
        for folded in [false, true, false] {
            if model.read_with(win, |m, _| m.agent.pending_ask().unwrap().collapsed) != folded {
                model.update(win, |m, _| {
                    m.agent.handle_intent(AgentIntent::AskToggleCollapsed);
                });
            }
            win.update(|w, _| w.refresh());
            win.run_until_parked();
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let labels: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
            assert_eq!(
                labels.iter().filter(|&&l| l == "Waiting for you").count(),
                1,
                "{labels:?}"
            );
            assert!(labels.contains(&format!("Command · {later}").as_str()), "{labels:?}");
            assert!(!labels.iter().any(|l| l.contains("Running")), "{labels:?}");
            let distinct = folded || detail == "Checking the working folder";
            view.read_with(win, |v, _| {
                let frame = v.frame.borrow();
                let has = |id| frame.controls.iter().any(|(name, _, _)| name == id);
                assert_eq!(has("burst:a"), distinct, "{labels:?}");
                assert!(has("act:b") && has("working-footer:1"));
                assert_eq!(has("answer:ask:once"), !folded);
            });
            if distinct {
                assert!(labels.contains(&"Command requested"), "{labels:?}");
            }
        }
    }
}

#[gpui::test]
fn an_explicit_permission_takes_priority_over_the_mode_in_expanded_work(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.simulate_resize(size(px(428.), px(960.)));
    for mode in [None, Some("full-access"), Some("ask-first")] {
        model.update(win, |m, _| {
            m.agent.handle_event(parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","working":true,"turns":[{
                    "turn":1,"state":"working","message":"Check the build","mode":mode,
                    "acts":[
                        {"act":"a","kind":"command","state":"working","title":"Running cargo test","detail":"Check the folder","at":0,"order":1},
                        {"act":"b","kind":"read","state":"working","title":"Cargo.toml","at":0,"order":2}
                    ],
                    "requests":[{"request":"ask","act":"a","kind":"command","state":"waiting",
                        "title":"Run a command","detail":"cargo test",
                        "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}]
                }]
            })).unwrap());
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        super::click_drawer_control(&view, win, "burst:a");
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let labels: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
        assert!(labels.contains(&"Command · cargo test"), "{mode:?}: {labels:?}");
        assert!(!labels.iter().any(|l| l.contains("Running")), "{labels:?}");
        assert!(labels.contains(&"Reading Cargo.toml") && labels.contains(&"Allow once"));
        super::click_drawer_control(&view, win, "burst:a");
    }
}

#[gpui::test]
fn a_command_card_only_replaces_a_matching_preview_of_its_input(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.simulate_resize(size(px(428.), px(960.)));
    let start = format!("printf 'Start\n{}", "one line\n".repeat(398));
    let full = format!("{start}{}End'", "one line\n".repeat(12));
    for (preview, distinct) in [
        (format!("{start}… 13 more lines"), false),
        (format!("{start}… 14 more lines"), true),
        (format!("{start}Other details"), true),
        (format!("Different start\n{start}… 13 more lines"), true),
    ] {
        model.update(win, |m, _| {
            m.agent.handle_event(parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","working":true,"turns":[{
                    "turn":1,"state":"working","message":"Print the list","mode":"ask-first",
                    "acts":[{"act":"a","kind":"command","title":"Print the list","state":"working","detail":preview,"at":0}],
                    "requests":[{"request":"ask","act":"a","kind":"command","state":"waiting",
                        "title":"Print the list","detail":full,
                        "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}]
                }]
            })).unwrap());
        });
        for folded in [false, true, false] {
            if model.read_with(win, |m, _| m.agent.pending_ask().unwrap().collapsed) != folded {
                model.update(win, |m, _| m.agent.handle_intent(AgentIntent::AskToggleCollapsed));
            }
            win.update(|w, _| w.refresh());
            win.run_until_parked();
            view.read_with(win, |v, _| {
                let frame = v.frame.borrow();
                let has = |id| frame.controls.iter().any(|(name, _, _)| name == id);
                assert_eq!(has("act:a"), folded || distinct);
                assert_eq!(has("answer:ask:once"), !folded);
            });
        }
    }
}

#[gpui::test]
fn an_approval_keeps_distinct_live_work_visible(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (_, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(420.), px(960.)));
    for (id, detail, command, expected) in [
        ("a", "", "Check the build", "Wants to run cargo test"),
        (
            "a",
            "Preparing the test folder",
            "cargo test",
            "Wants to run cargo test",
        ),
        ("b", "", "cargo test", "Running cargo test"),
    ] {
        model.update(win, |m, _| {
            m.agent.handle_event(parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","working":true,"turns":[{
                    "turn":1,"state":"working","message":"Check the build",
                    "acts":[{"act":id,"kind":"command","title":"cargo test","state":"working","detail":detail,"at":0}],
                    "requests":[{"request":"ask","act":"a","kind":"command","state":"waiting",
                        "title":"Run a command","detail":command,
                        "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}]
                }]
            })).unwrap());
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        win.executor().advance_clock(NAME_AFTER);
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let labels: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
        assert!(
            labels.contains(&expected) && labels.contains(&"Waiting for you"),
            "{labels:?}"
        );
        assert!(labels.contains(&"Collapse Allow this command?"));
    }
}

fn monitoring_thread(requests: Value) -> Value {
    json!({
        "reply":"resumed","thread":"parent","working":true,"turns":[{
            "turn":1,"state":"working","message":"Watch the build","mode":"ask-first",
            "acts":[
                {"act":"build","kind":"command","title":"cargo build","state":"working",
                    "detail":"Checking crates\n".repeat(30),"at":0},
                {"act":"watch","kind":"command","title":"tail -f build.log","state":"working",
                    "detail":"Building the application\n".repeat(30),"at":0}
            ],
            "requests":requests
        }]
    })
}

#[test]
fn two_open_logs_leave_space_for_the_conversation_on_a_short_display() {
    use crate::agent::ThreadAction;
    let (mut cx, model) = super::large_text_drawer(child_drawer);
    model.update(&mut cx, |m, _| {
        m.agent
            .handle_event(parse_agent_event(&monitoring_thread(json!([]))).unwrap());
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Act("build".into())));
        m.agent.handle_intent(AgentIntent::Action(ThreadAction::Waits));
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    for (width, height) in [(360., 480.), (360., 720.), (740., 900.)] {
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let line = f32::from(v.palette(cx).mono.line(17.));
            let area = v.frame.borrow().thread_area.unwrap();
            let tails = v.live_tails().borrow();
            let upper = tails["live-act:build"].handle.bounds();
            let lower = tails["wait-act:watch"].handle.bounds();
            for entry in tails.values() {
                let end = entry.handle.max_offset().y;
                assert_eq!(f32::from(end) % line, 0., "{end:?} at {height}");
                assert_eq!(entry.handle.offset().y, -end);
            }
            assert!(
                area.size.height >= upper.size.height + px(54.),
                "{area:?} for {upper:?} at {height}"
            );
            assert!(
                upper.size.height >= px(60.) && lower.size.height >= px(60.),
                "{upper:?} {lower:?}"
            );
            assert!(
                upper.bottom() <= lower.top() && lower.bottom() < px(height),
                "{upper:?} {lower:?}"
            );
        });
    }
    let paused = view.read_with(win, |v, _| v.live_tails().borrow()["wait-act:watch"].handle.clone());
    paused.set_offset(gpui::point(px(0.), px(-34.)));
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    win.simulate_resize(size(px(360.), px(480.)));
    win.run_until_parked();
    assert_eq!(paused.offset().y, px(-34.));
    view.read_with(win, |v, _| {
        let tails = v.live_tails().borrow();
        let following = &tails["live-act:build"].handle;
        assert_eq!(following.offset().y, -following.max_offset().y);
    });
}

#[test]
fn an_incoming_approval_and_wait_details_can_each_be_opened_with_the_draft_intact() {
    use crate::agent::ThreadAction;
    let (mut cx, model) = super::large_text_drawer(child_drawer);
    let request = json!([{"request":"ask","kind":"command","state":"waiting","title":"Run a command",
        "detail":"git diff --stat","answers":[{"answer":"once","name":"Allow once"},
            {"answer":"always","name":"Always allow"},{"answer":"no","name":"Reject"}]}]);
    model.update(&mut cx, |m, _| {
        m.agent
            .handle_event(parse_agent_event(&monitoring_thread(request)).unwrap());
        m.agent
            .handle_intent(AgentIntent::DraftChanged("Keep these results".into()));
        m.agent.handle_intent(AgentIntent::AskToggleCollapsed);
        m.agent.handle_intent(AgentIntent::Action(ThreadAction::Waits));
        m.agent.handle_intent(AgentIntent::AskToggleCollapsed);
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    for (index, decision) in [true, false, true, false].into_iter().enumerate() {
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            let snapshot = agent.render_snapshot();
            assert_eq!(snapshot.waits_folded, decision);
            assert_eq!(agent.pending_ask().unwrap().collapsed, !decision);
            assert_eq!(agent.current_draft(), "Keep these results");
            let frame = v.frame.borrow();
            let mut ids = vec!["waits", "stop-wait-turn", "stop"];
            if decision {
                ids.extend(["answer:ask:once", "answer:ask:always", "answer:ask:no"]);
            }
            for id in ids {
                let bounds = frame.controls.iter().find(|(name, _, _)| name == id).unwrap().1;
                assert!(bounds.top() >= px(0.) && bounds.bottom() <= px(480.), "{id} {bounds:?}");
            }
            let area = frame.thread_area.unwrap();
            assert!(area.size.height >= px(24.), "{area:?}");
            if !decision {
                let tails = v.live_tails().borrow();
                let watch = &tails["wait-act:watch"].handle;
                if index == 1 {
                    watch.set_offset(gpui::point(px(0.), px(-34.)));
                } else {
                    assert_eq!(watch.offset().y, px(-34.));
                }
            }
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        if decision {
            super::click_drawer_control(&view, win, "waits");
        } else {
            super::click_drawer_control(&view, win, "pending-ask-toggle:ask");
        }
    }
}

#[gpui::test]
fn a_permission_must_be_painted_before_a_shortcut_or_click_can_answer_it(cx: &mut TestAppContext) {
    use gpui::{Focusable, MouseButton};
    cx.update(crate::ui::bind_keys);
    for input in ["release", "click", "shortcut"] {
        for same_id in [true, false] {
            let model = child_drawer(cx);
            let command = |id, detail| {
                parse_agent_event(&monitoring_thread(json!([{
                    "request":id,"kind":"command","state":"waiting","detail":detail,
                    "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
                }])))
                .unwrap()
            };
            model.update(cx, |m, _| {
                m.agent.handle_event(command("ask", "printf FIRST"));
            });
            let (view, win) =
                cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
            win.simulate_resize(size(px(427.), px(960.)));
            win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
            win.run_until_parked();
            let position = view.read_with(win, |v, _| {
                v.frame
                    .borrow()
                    .controls
                    .iter()
                    .find(|(key, _, _)| key == "answer:ask:once")
                    .unwrap()
                    .1
                    .center()
            });
            win.update(gpui::Window::simulate_next_frame);
            if input == "release" {
                win.simulate_mouse_down(position, MouseButton::Left, Default::default());
                win.run_until_parked();
            }
            let id = if same_id { "ask" } else { "next" };
            model.update(win, |m, _| {
                m.agent.handle_event(command(id, "printf SECOND"));
            });
            if input == "release" {
                win.update(|w, _| w.refresh());
                win.run_until_parked();
                win.update(gpui::Window::simulate_next_frame);
            }
            for expected in [None, Some("once")] {
                if input == "shortcut" {
                    win.simulate_keystrokes("alt-1");
                } else if input == "release" && expected.is_none() {
                    win.simulate_mouse_up(position, MouseButton::Left, Default::default());
                } else {
                    win.simulate_click(position, Default::default());
                }
                win.run_until_parked();
                model.read_with(win, |m, _| {
                    let request = &m.agent.state().turns()[0].requests[0];
                    assert_eq!(request.detail, "printf SECOND");
                    assert_eq!(request.sending.as_deref(), expected, "{input} same id {same_id}");
                });
                win.update(|w, _| w.refresh());
                win.run_until_parked();
                win.update(gpui::Window::simulate_next_frame);
            }
        }
    }
}

fn day_question(prompt: &str) -> Value {
    let mut thread = monitoring_thread(json!([{
        "request":"ask","kind":"question","state":"waiting",
        "questions":[{"id":"day","prompt":prompt,"options":[{"id":"today","label":"Today"}]}]
    }]));
    thread["turns"][0]["acts"] = json!([]);
    thread
}

#[gpui::test]
fn a_file_path_picked_for_a_message_cannot_turn_into_a_custom_answer(cx: &mut TestAppContext) {
    use super::projects::deliver;
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(428.), px(720.)));
    let mut thread = day_question("When do we leave?");
    let mut request = thread["turns"][0]["requests"][0].take();
    thread["turns"][0]["requests"] = json!([]);
    deliver(&view, win, thread);
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Read ");
    win.run_until_parked();
    super::click_drawer_control(&view, win, "reference-files");
    assert!(win.did_prompt_for_paths());
    request["event"] = json!("request");
    request["thread"] = json!("parent");
    request["turn"] = json!(1);
    deliver(&view, win, request);
    super::click_drawer_control(&view, win, "answer-question");
    win.simulate_input("Tomorrow");
    win.run_until_parked();
    win.simulate_path_prompt_response(|_| Some(vec!["/work/travel".into()]));
    win.run_until_parked();
    model.read_with(win, |m, _| {
        let question = m.agent.pending_question().unwrap();
        assert_eq!(question.custom_answer, "Tomorrow");
        assert_eq!(m.agent.draft_for("parent"), Some("Read "));
        assert!(!question.sending);
    });
}

#[gpui::test]
fn a_delayed_path_cannot_replace_a_new_selection(cx: &mut TestAppContext) {
    use super::projects::deliver;
    use gpui::Focusable;

    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(428.), px(720.)));
    deliver(&view, win, day_question("Which file?"));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Read this");
    win.run_until_parked();
    super::click_drawer_control(&view, win, "reference-files");
    assert!(win.did_prompt_for_paths());
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_keystrokes("ctrl-a");
    win.simulate_path_prompt_response(|_| Some(vec!["/work/travel".into()]));
    win.run_until_parked();
    let notice = "Couldn’t paste here. Try again.";
    assert!(super::projects::has(win, gpui::Role::Status, notice));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_string()),
        "Read this"
    );
    win.simulate_input("Keep this");
    win.run_until_parked();
    assert!(!super::projects::has(win, gpui::Role::Status, notice));
    model.read_with(win, |m, _| {
        let question = m.agent.pending_question().unwrap();
        assert_eq!(question.custom_answer, "Keep this");
        assert!(!question.sending);
    });
}

#[gpui::test]
fn a_question_accepts_text_and_references_and_does_not_stage_a_hidden_file(cx: &mut TestAppContext) {
    use super::projects::{control_bounds, deliver, has};
    use gpui::{ClipboardItem, Focusable, Image, ImageFormat, Role};
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(428.), px(720.)));
    deliver(&view, win, day_question("Which file?"));
    assert!(control_bounds(&view, win, "attach-files").is_none());
    let notice = "Answers accept text only.";
    win.update(|w, cx| {
        w.focus(&view.read(cx).input.focus_handle(cx), cx);
        let pixels = image::RgbaImage::from_pixel(2, 2, image::Rgba([40, 50, 25, 255]));
        let image = Image::from_bytes(ImageFormat::Png, crate::capture::png(&pixels).unwrap());
        cx.write_to_clipboard(ClipboardItem::new_image(&image));
    });
    win.simulate_keystrokes("ctrl-v");
    win.run_until_parked();
    assert!(has(win, Role::Status, notice));
    assert!(model.read_with(win, |m, _| m.agent.render_snapshot().staged_images.is_empty()));
    super::click_drawer_control(&view, win, "reference-files");
    assert!(win.did_prompt_for_paths());
    win.simulate_path_prompt_response(|_| Some(vec!["/work/notes".into()]));
    win.run_until_parked();
    assert!(!has(win, Role::Status, notice));
    win.update(|w, cx| {
        w.focus(&view.read(cx).input.focus_handle(cx), cx);
        cx.write_to_clipboard(ClipboardItem::new_string("from Friday".into()));
    });
    win.simulate_keystrokes("ctrl-v");
    win.run_until_parked();
    model.read_with(win, |m, _| {
        let question = m.agent.pending_question().unwrap();
        assert_eq!(question.custom_answer, "@\"/work/notes\" from Friday");
        assert!(m.agent.render_snapshot().staged_documents.is_empty());
        assert!(!question.sending);
    });
}

#[gpui::test]
fn a_delayed_text_paste_belongs_only_to_the_message_or_answer_it_started_in(cx: &mut TestAppContext) {
    use super::projects::deliver;
    use gpui::Focusable;
    use std::time::Duration;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for situation in [
        "incoming",
        "reworded",
        "stopped",
        "answer",
        "submit",
        "selection",
        "typing",
    ] {
        let model = child_drawer(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
        win.simulate_resize(size(px(428.), px(720.)));
        let mut thread = day_question("When do we leave?");
        let mut incoming = thread["turns"][0]["requests"][0].clone();
        if situation == "incoming" {
            thread["turns"][0]["requests"] = json!([]);
        }
        deliver(&view, win, thread);
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        if matches!(situation, "submit" | "typing" | "selection") {
            win.simulate_input("On ");
            win.run_until_parked();
        }
        win.update(|_, cx| {
            view.update(cx, |this, cx| {
                let (key, _) = this.model.update(cx, |m, _| m.agent.attachment_intake_context());
                let delay = cx.background_executor().timer(Duration::from_secs(2));
                let task = cx.background_executor().spawn(async move {
                    delay.await;
                    Ok(b"Friday".to_vec())
                });
                this.receive_pasted_text(key, task, cx);
            });
        });
        win.run_until_parked();
        match situation {
            "incoming" => {
                incoming["event"] = json!("request");
                incoming["thread"] = json!("parent");
                incoming["turn"] = json!(1);
                deliver(&view, win, incoming);
            }
            "reworded" => deliver(&view, win, day_question("When do we return?")),
            "stopped" => super::click_drawer_control(&view, win, "stop"),
            "submit" => win.simulate_keystrokes("enter"),
            "typing" => win.simulate_input(" here"),
            "selection" => win.simulate_keystrokes("ctrl-a"),
            _ => {}
        }
        win.run_until_parked();
        win.executor().advance_clock(Duration::from_secs(3));
        win.run_until_parked();
        if situation == "typing" {
            win.simulate_input("!");
            win.run_until_parked();
        }
        model.read_with(win, |m, _| {
            let question = m.agent.pending_question();
            assert!(m.agent.state().turns()[0].requests[0].sending.is_none(), "{situation}");
            match situation {
                "incoming" => {
                    assert!(question.is_none());
                    assert_eq!(m.agent.draft_for("parent"), Some("Friday"));
                }
                "reworded" => assert!(question.unwrap().custom_answer.is_empty()),
                "stopped" => assert!(m.agent.current_draft().is_empty()),
                "submit" => assert_eq!(question.unwrap().custom_answer, "On Friday"),
                "typing" => assert_eq!(question.unwrap().custom_answer, "On Friday here!"),
                "selection" => assert_eq!(question.unwrap().custom_answer, "On "),
                _ => assert_eq!(question.unwrap().custom_answer, "Friday"),
            }
        });
    }
}

#[gpui::test]
fn incoming_questions_leave_the_keyboard_and_the_selection_in_the_note_until_answer_is_chosen(cx: &mut TestAppContext) {
    use super::projects::deliver;
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for (width, height, via) in [
        (360., 480., "stop"),
        (428., 960., "click"),
        (760., 720., "keys"),
        (360., 720., "shortcut"),
    ] {
        let model = child_drawer(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
        win.simulate_resize(size(px(width), px(height)));
        let mut thread = day_question("Which day?");
        let request = thread["turns"][0]["requests"][0].take();
        thread["turns"][0]["requests"] = json!([]);
        deliver(&view, win, thread);
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep me");
        win.simulate_keystrokes("shift-left shift-left");
        let mut incoming = request;
        incoming["event"] = json!("request");
        incoming["thread"] = json!("parent");
        incoming["turn"] = json!(1);
        deliver(&view, win, incoming);
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        win.simulate_input("my place");
        win.run_until_parked();
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "Keep my place");
            assert_eq!(m.agent.draft_for("parent"), Some("Keep my place"));
            assert!(m.agent.pending_question().is_none());
            assert!(m.agent.pending_ask().unwrap().collapsed);
        });
        assert!(view.read_with(win, |v, _| {
            v.frame
                .borrow()
                .controls
                .iter()
                .any(|(id, _, _)| id == "answer-question")
        }));
        match via {
            "keys" => {
                win.simulate_keystrokes("enter");
                win.run_until_parked();
                win.update(|w, cx| assert!(view.read(cx).decision_focus().unwrap().heading.is_focused(w)));
                assert_eq!(
                    model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
                    "Keep my place"
                );
                win.simulate_keystrokes("enter");
            }
            "shortcut" => win.simulate_keystrokes("alt-1"),
            "click" => super::click_drawer_control(&view, win, "answer-question"),
            _ => {}
        }
        if via != "stop" {
            win.run_until_parked();
            win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
            win.simulate_input("Tomorrow");
            win.run_until_parked();
            model.read_with(win, |m, _| {
                let q = m.agent.pending_question().unwrap();
                assert!(q.selected_options.is_empty() && !q.sending);
                assert_eq!(q.custom_answer, "Tomorrow");
                assert_eq!(m.agent.draft_for("parent"), Some("Keep my place"));
            });
        }
        super::click_drawer_control(&view, win, "stop");
        win.simulate_input(" here");
        win.run_until_parked();
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "Keep my place here");
            assert!(m.agent.state().turns()[0].requests[0].sending.is_none());
        });
    }
}

#[gpui::test]
fn stopping_a_question_does_not_put_send_under_the_pointer(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for (width, height) in [(213., 133.), (360., 480.), (428., 960.), (720., 820.)] {
        let model = child_drawer(cx);
        model.update(cx, |m, _| {
            m.agent
                .handle_event(parse_agent_event(&day_question("Which day?")).unwrap());
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
        win.simulate_resize(size(px(width), px(height)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Tomorrow");
        win.run_until_parked();
        let bounds = |win: &gpui::VisualTestContext, id: &str| {
            view.read_with(win, |v, _| {
                v.frame
                    .borrow()
                    .controls
                    .iter()
                    .find(|(name, _, _)| name == id)
                    .unwrap()
                    .1
            })
        };
        let stop = bounds(win, "stop");
        super::click_drawer_control(&view, win, "stop");
        let send = bounds(win, "send");
        assert!(stop.right() <= send.left(), "width {width}: {stop:?}, {send:?}");
    }
}

#[gpui::test]
fn the_second_click_of_a_double_click_cannot_send_a_draft_or_an_answer(cx: &mut TestAppContext) {
    use gpui::{Focusable, MouseButton, MouseDownEvent, MouseUpEvent};
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for target in ["send", "submit-answer"] {
        let model = child_drawer(cx);
        if target == "submit-answer" {
            model.update(cx, |m, _| {
                m.agent
                    .handle_event(parse_agent_event(&day_question("Which day?")).unwrap());
            });
        }
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
        win.simulate_resize(size(px(428.), px(960.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Tomorrow");
        win.run_until_parked();
        let position = view.read_with(win, |v, _| {
            v.frame
                .borrow()
                .controls
                .iter()
                .find(|(name, _, _)| name == target)
                .unwrap()
                .1
                .center()
        });
        win.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count: 2,
            first_mouse: false,
            modifiers: Default::default(),
        });
        win.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            click_count: 2,
            modifiers: Default::default(),
        });
        win.run_until_parked();
        let sending = |win: &gpui::VisualTestContext| {
            model.read_with(win, |m, _| {
                m.agent
                    .pending_question()
                    .map_or_else(|| m.agent.state().sending(), |q| q.sending)
            })
        };
        assert!(!sending(win), "{target}");
        super::click_drawer_control(&view, win, target);
        assert!(sending(win), "{target}");
    }
}

#[gpui::test]
fn stopping_from_a_reviewed_command_closes_the_decision_and_returns_typing_to_the_draft(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        let mut thread = monitoring_thread(json!([{
            "request":"ask","kind":"command","state":"waiting","title":"Run a command","detail":"printf HARBOR",
            "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
        }]));
        thread["turns"][0]["acts"] = json!([]);
        m.agent.handle_event(parse_agent_event(&thread).unwrap());
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.simulate_resize(size(px(428.), px(800.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Keep");
    win.run_until_parked();
    super::click_drawer_control(&view, win, "review-request");
    super::focus_button(win, "Allow once");
    super::click_drawer_control(&view, win, "stop");
    win.simulate_keystrokes("alt-1");
    win.simulate_input(" these notes");
    win.run_until_parked();
    assert!(win.debug_bounds("review-request").is_none());
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let labels: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
    assert!(labels.contains(&"Stopping"), "{labels:?}");
    assert!(
        !labels
            .iter()
            .any(|s| matches!(*s, "Waiting for you" | "Allow once" | "Reject"))
    );
    model.read_with(win, |m, _| {
        assert!(m.agent.state().turns()[0].requests[0].sending.is_none());
        assert_eq!(m.agent.current_draft(), "Keep these notes");
    });
}

#[gpui::test]
fn a_delayed_choice_only_answers_the_question_that_was_shown(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        m.agent
            .handle_event(parse_agent_event(&day_question("When do we leave?")).unwrap());
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(840.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    for reworded in [true, false] {
        win.simulate_keystrokes("alt-1");
        win.run_until_parked();
        assert!(view.read_with(win, |v, _| v.question_advance_task.is_some()));
        model.update(win, |m, _| {
            m.agent
                .handle_event(parse_agent_event(&day_question("When do we return?")).unwrap());
        });
        win.update(|w, _| w.refresh());
        win.executor().advance_clock(std::time::Duration::from_millis(220));
        win.run_until_parked();
        model.read_with(win, |m, _| {
            let q = m.agent.pending_question().unwrap();
            assert_eq!(q.active_question.prompt, "When do we return?");
            assert_eq!(q.sending, !reworded);
        });
    }
}

#[gpui::test]
fn a_release_on_a_reworded_question_cannot_submit_the_earlier_answer(cx: &mut TestAppContext) {
    use gpui::{Focusable, MouseButton};
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        m.agent
            .handle_event(parse_agent_event(&day_question("When do we leave?")).unwrap());
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(840.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Tomorrow");
    win.run_until_parked();
    let position = view.read_with(win, |v, _| {
        v.frame
            .borrow()
            .controls
            .iter()
            .find(|(key, _, _)| key == "submit-answer")
            .unwrap()
            .1
            .center()
    });
    win.simulate_mouse_down(position, MouseButton::Left, Default::default());
    win.run_until_parked();
    model.update(win, |m, _| {
        m.agent
            .handle_event(parse_agent_event(&day_question("When do we return?")).unwrap());
    });
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    win.simulate_mouse_up(position, MouseButton::Left, Default::default());
    win.run_until_parked();
    model.read_with(win, |m, _| {
        let q = m.agent.pending_question().unwrap();
        assert_eq!(q.active_question.prompt, "When do we return?");
        assert!(!q.sending);
    });
    win.simulate_click(position, Default::default());
    win.run_until_parked();
    assert!(model.read_with(win, |m, _| m.agent.pending_question().unwrap().sending));
}

#[gpui::test]
fn declining_a_question_requires_a_fresh_key_press(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        let thread = monitoring_thread(json!([{
            "request":"ask","kind":"question","state":"waiting",
            "answers":[{"answer":"no","name":"Skip"}],"questions":[{"id":"when","prompt":"When?"}]
        }]));
        m.agent.handle_event(parse_agent_event(&thread).unwrap());
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(840.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Tomorrow");
    win.run_until_parked();
    super::focus_button(win, "Decline to answer");
    super::repeat_and_release(win, "enter");
    model.read_with(win, |m, _| {
        let q = m.agent.pending_question().unwrap();
        assert!(!q.sending);
        assert_eq!(q.custom_answer, "Tomorrow");
    });
    super::press_and_hold(win, "enter");
    assert!(model.read_with(win, |m, _| m.agent.pending_question().unwrap().sending));
}

#[gpui::test]
fn a_key_held_before_focusing_submit_cannot_send_an_answer_or_advance(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for key in ["enter", "space"] {
        let model = child_drawer(cx);
        model.update(cx, |m, _| {
            let thread = monitoring_thread(json!([{
                "request":"ask","kind":"question","state":"waiting",
                "questions":[{"id":"when","prompt":"When?"},{"id":"where","prompt":"Where?"}]
            }]));
            m.agent.handle_event(parse_agent_event(&thread).unwrap());
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(840.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        for (label, text) in [("Next", "Tomorrow"), ("Submit", "At the pier")] {
            win.simulate_input(text);
            win.run_until_parked();
            super::focus_button(win, label);
            let before = model.read_with(win, |m, _| m.agent.pending_question().unwrap());
            assert_eq!(before.custom_answer, text);
            super::repeat_and_release(win, key);
            assert_eq!(
                model.read_with(win, |m, _| m.agent.pending_question()).as_ref(),
                Some(&before)
            );
            super::press_and_hold(win, key);
            model.read_with(win, |m, _| {
                let now = m.agent.pending_question().unwrap();
                assert_eq!(now.question_index, 1);
                assert_eq!(now.sending, label == "Submit");
            });
        }
    }
}

#[gpui::test]
fn a_key_held_before_focusing_send_leaves_the_draft_alone(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for key in ["enter", "space"] {
        let model = child_drawer(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(840.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Can we continue?");
        win.run_until_parked();
        super::focus_button(win, "Send message");
        super::repeat_and_release(win, key);
        model.read_with(win, |m, _| {
            assert!(!m.agent.state().sending());
            assert_eq!(m.agent.current_draft(), "Can we continue?");
        });
        super::press_and_hold(win, key);
        assert!(model.read_with(win, |m, _| m.agent.state().sending()));
    }
}

#[gpui::test]
fn a_held_key_cannot_answer_a_newly_focused_permission(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for key in ["enter", "space"] {
        let model = child_drawer(cx);
        model.update(cx, |m, _| {
            let thread = monitoring_thread(json!([{
                "request":"ask","kind":"command","state":"waiting","detail":"printf HARBOR",
                "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
            }]));
            m.agent.handle_event(parse_agent_event(&thread).unwrap());
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 420., false, cx));
        win.simulate_resize(size(px(420.), px(800.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        super::focus_button(win, "Allow once");
        super::repeat_and_release(win, key);
        model.read_with(win, |m, _| {
            assert!(m.agent.state().turns()[0].requests[0].sending.is_none(), "{key}");
        });
        super::press_and_hold(win, key);
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.state().turns()[0].requests[0].sending.as_deref(), Some("once"));
        });
    }
}

#[gpui::test]
fn only_the_advertised_number_shortcuts_answer_permissions_and_sharing(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    for share in [false, true] {
        let model = child_drawer(cx);
        let mut thread = monitoring_thread(json!([]));
        if share {
            thread["turns"][0]["share_requests"] = json!([{"request":"ask","kind":"clipboard","state":"waiting"}]);
        } else {
            thread["turns"][0]["requests"] = json!([{
                "request":"ask","kind":"command","state":"waiting","detail":"printf HARBOR",
                "answers":[{"answer":"once","name":"Allow once"},{"answer":"always","name":"Always allow"},
                    {"answer":"no","name":"Reject"}]
            }]);
        }
        model.update(cx, |m, _| {
            m.agent.handle_event(parse_agent_event(&thread).unwrap());
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
        win.simulate_resize(size(px(960.), px(800.)));
        win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        win.simulate_keystrokes("ctrl-l");
        win.run_until_parked();
        win.update(|w, cx| assert!(view.read(cx).navigation().focused(w).is_some()));
        win.simulate_keystrokes("alt-1 alt-2 alt-3");
        win.run_until_parked();
        model.read_with(win, |m, _| {
            let turn = &m.agent.state().turns()[0];
            assert!(turn.requests.iter().all(|ask| ask.sending.is_none()));
            assert!(turn.share_requests.iter().all(|ask| ask.sending.is_none()));
        });
        win.simulate_resize(size(px(420.), px(800.)));
        win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        for (keys, expected) in [("1 2 3", None), ("alt-3", Some("no"))] {
            win.simulate_keystrokes(keys);
            win.run_until_parked();
            model.read_with(win, |m, _| {
                let turn = &m.agent.state().turns()[0];
                let sending = if share {
                    turn.share_requests[0].sending.as_deref()
                } else {
                    turn.requests[0].sending.as_deref()
                };
                assert_eq!(sending, expected, "share {share}, keys {keys}");
            });
        }
    }
}

#[gpui::test]
fn a_shortcut_reveals_a_folded_decision_before_it_can_authorize_anything(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        let request = json!([{"request":"ask","kind":"command","state":"waiting","title":"Run a command",
            "detail":"git diff --stat","answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}]);
        m.agent.handle_event(parse_agent_event(&monitoring_thread(request)).unwrap());
        m.agent.handle_intent(AgentIntent::AskToggleCollapsed);
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(420.), px(800.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    for answer in [None, None, Some("once")] {
        if answer.is_some() {
            win.update(gpui::Window::simulate_next_frame);
        }
        win.simulate_keystrokes("alt-1");
        win.run_until_parked();
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.state().turns()[0].requests[0].sending.as_deref(), answer);
            if answer.is_none() {
                assert!(!m.agent.pending_ask().unwrap().collapsed);
            }
        });
    }
}

#[gpui::test]
fn a_pending_permission_keeps_the_composer_border_in_step_with_the_caret(cx: &mut TestAppContext) {
    use gpui::Focusable;
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(427.), px(960.)));
    let border = |win: &mut gpui::VisualTestContext, focus_input| {
        win.update(|w, cx| {
            let v = view.read(cx);
            let focus = if focus_input {
                v.input.focus_handle(cx)
            } else {
                v.focus.clone()
            };
            w.focus(&focus, cx);
            w.refresh();
        });
        win.run_until_parked();
        let bounds = win.debug_bounds("composer-surround").unwrap();
        win.update(|w, cx| {
            assert_eq!(view.read(cx).input.focus_handle(cx).is_focused(w), focus_input);
            let scale = w.scale_factor();
            w.painted_quads()
                .iter()
                .find(|q| {
                    (q.bounds.left().0 - f32::from(bounds.left()) * scale).abs() < 1.
                        && (q.bounds.top().0 - f32::from(bounds.top()) * scale).abs() < 1.
                        && (q.bounds.right().0 - f32::from(bounds.right()) * scale).abs() < 1.
                        && q.border_widths.left.0 > 0.
                })
                .unwrap()
                .border_color
        })
    };
    let idle = border(win, false);
    let active = border(win, true);
    assert_ne!(active, idle);
    let request = json!([{"request":"ask","kind":"command","state":"waiting","title":"Run a command",
        "detail":"git diff --stat","answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}]);
    model.update(win, |m, _| {
        m.agent
            .handle_event(parse_agent_event(&monitoring_thread(request)).unwrap());
        assert!(m.agent.state().waiting());
    });
    assert_eq!(border(win, true), active);
    assert_eq!(border(win, false), idle);
}

#[gpui::test]
fn a_one_time_permission_stands_out_without_focusing_or_separating_any_answer(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let request = json!([{"request":"ask","kind":"command","state":"waiting","title":"Run a command",
        "detail":"git diff --stat","answers":[{"answer":"once","name":"Allow once"},
            {"answer":"always","name":"Always allow"},{"answer":"no","name":"Reject"}]}]);
    model.update(cx, |m, _| {
        m.agent
            .handle_event(parse_agent_event(&monitoring_thread(request)).unwrap());
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    for (width, height) in [(427., 960.), (360., 720.), (360., 480.)] {
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        view.read_with(win, |v, _| {
            let frame = v.frame.borrow();
            let bounds = |key: &str| frame.controls.iter().find(|(id, _, _)| id == key).unwrap().1;
            let once = bounds("answer:ask:once");
            let always = bounds("answer:ask:always");
            let reject = bounds("answer:ask:no");
            if height >= 620. {
                assert_eq!(always.top() - once.bottom(), reject.top() - always.bottom());
                assert_eq!(once.left(), reject.left());
                assert_eq!(always.right(), once.right());
            } else {
                assert_eq!(always.left() - once.right(), reject.left() - always.right());
            }
        });
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(tree.nodes.iter().any(|(_, node)| node.role() == gpui::Role::Button
            && node.label() == Some("Always allow\nFuture commands may run without asking.")));
        win.update(|w, _| {
            let fill = |label| {
                let bounds = tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some(label))
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap();
                w.painted_quads()
                    .iter()
                    .find(|q| {
                        (f64::from(q.bounds.left().0) - bounds.x0).abs() < 1.
                            && (f64::from(q.bounds.top().0) - bounds.y0).abs() < 1.
                            && (f64::from(q.bounds.right().0) - bounds.x1).abs() < 1.
                    })
                    .and_then(|q| q.background.as_solid())
                    .unwrap()
            };
            assert_ne!(fill("Allow once"), fill("Reject"));
            assert!(tree.nodes.iter().all(|(id, n)| {
                *id != tree.focus
                    || !matches!(
                        n.label(),
                        Some("Allow once" | "Reject" | "Always allow\nFuture commands may run without asking.")
                    )
            }));
            assert_eq!(
                fill("Always allow\nFuture commands may run without asking."),
                fill("Reject")
            );
        });
    }
}

#[gpui::test]
fn consecutive_permissions_require_separate_decisions_and_keep_keyboard_focus(cx: &mut TestAppContext) {
    use gpui::{Focusable, MouseButton, MouseDownEvent, MouseUpEvent};
    cx.update(crate::ui::bind_keys);
    for keyboard in [false, true] {
        let model = child_drawer(cx);
        let mut first = json!({"request":"first","kind":"command","state":"waiting","title":"Run a command",
            "detail":"printf HARBOR","answers":[{"answer":"once","name":"Allow once"},
                {"answer":"always","name":"Always allow"},{"answer":"no","name":"Reject"}]});
        let mut second = first.clone();
        second["request"] = json!("second");
        model.update(cx, |m, _| {
            m.agent
                .handle_event(parse_agent_event(&monitoring_thread(json!([first]))).unwrap());
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
        win.simulate_resize(size(px(420.), px(960.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        let choice = |win: &mut gpui::VisualTestContext, id: &str| {
            view.read_with(win, |v, _| {
                v.frame
                    .borrow()
                    .controls
                    .iter()
                    .find(|(key, _, _)| key == id)
                    .unwrap()
                    .1
                    .center()
            })
        };
        let position = choice(win, "answer:first:once");
        win.update(gpui::Window::simulate_next_frame);
        if keyboard {
            super::click_drawer_control(&view, win, "pending-ask-toggle:first");
            win.simulate_keystrokes("alt-1");
            win.update(gpui::Window::simulate_next_frame);
            win.simulate_keystrokes("alt-1");
            win.run_until_parked();
        } else {
            super::click_drawer_control(&view, win, "answer:first:once");
        }
        model.update(win, |m, _| {
            assert_eq!(m.agent.state().turns()[0].requests[0].sending.as_deref(), Some("once"));
            first["state"] = json!("answered");
            first["answer"] = json!("once");
            m.agent
                .handle_event(parse_agent_event(&monitoring_thread(json!([first, second]))).unwrap());
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        assert_eq!(choice(win, "answer:second:once"), position);
        win.update(gpui::Window::simulate_next_frame);
        if keyboard {
            win.simulate_keystrokes("alt-3");
            win.run_until_parked();
        } else {
            win.simulate_event(MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count: 2,
                first_mouse: false,
                modifiers: Default::default(),
            });
            win.simulate_event(MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count: 2,
                modifiers: Default::default(),
            });
            win.run_until_parked();
            model.read_with(win, |m, _| {
                assert!(m.agent.state().turns()[0].requests[1].sending.is_none());
            });
            super::click_drawer_control(&view, win, "answer:second:no");
        }
        model.read_with(win, |m, _| {
            let requests = &m.agent.state().turns()[0].requests;
            assert_eq!(requests[0].answer.as_deref(), Some("once"));
            assert_eq!(requests[1].sending.as_deref(), Some("no"));
        });
        assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
    }
}

#[gpui::test]
fn only_the_same_command_in_the_same_turn_and_scope_is_a_repeat(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (_, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(420.), px(960.)));
    let request = json!({"request":"new","kind":"command","state":"waiting","title":"Run a command",
        "detail":"printf HARBOR","answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]});
    for (field, value, repeated) in [
        ("answer", "once", true),
        ("answer", "no", true),
        ("path", "/work/another", false),
        ("subagent", "helper", false),
        ("detail", "printf HARBOR2", false),
        ("kind", "edit", false),
        ("state", "withdrawn", false),
        ("turn", "earlier", false),
    ] {
        let mut previous = request.clone();
        previous["request"] = json!("old");
        previous["state"] = json!("answered");
        previous["answer"] = json!("once");
        let mut thread = monitoring_thread(json!([request]));
        if field == "turn" {
            thread["turns"][0]["turn"] = json!(2);
            thread["turns"].as_array_mut().unwrap().insert(
                0,
                json!({
                    "turn":1,"message":"First","state":"done","requests":[previous]
                }),
            );
        } else {
            previous[field] = json!(value);
            thread["turns"][0]["requests"] = json!([previous, request]);
        }
        model.update(win, |m, _| {
            m.agent.handle_event(parse_agent_event(&thread).unwrap());
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let heading = if repeated {
            "Collapse Allow the same command?"
        } else {
            "Collapse Allow this command?"
        };
        assert!(
            tree.nodes.iter().any(|(_, n)| n.label() == Some(heading)),
            "{field}: {value}"
        );
    }
}

#[gpui::test]
fn a_command_named_after_a_tool_still_shows_the_exact_command(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (_, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.simulate_resize(size(px(428.), px(960.)));
    for title in [
        "Print crowbar_git_clone",
        "Print crowbar_apps_start",
        "crowbar_delegate",
    ] {
        let command = format!("printf '%s' '{title}'");
        model.update(win, |m, _| {
            let request = json!([{
                "request":"ask","kind":"command","state":"waiting","title":title,"detail":command,
                "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
            }]);
            m.agent
                .handle_event(parse_agent_event(&monitoring_thread(request)).unwrap());
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let labels: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
        assert!(labels.contains(&command.as_str()), "{title}: {labels:?}");
        assert!(!labels.iter().any(|l| l.contains("A Model can receive")), "{title}");
        assert!(labels.contains(&"Collapse Allow this command?") && labels.contains(&"Reject"));
    }
}

#[gpui::test]
fn a_docked_action_asks_for_permission_in_plain_language(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&json!({
            "reply":"resumed","thread":"parent","working":true,"turns":[{
                "turn":1,"state":"working","message":"Open the browser",
                "requests":[{"request":"ask","kind":"other","state":"waiting",
                    "title":"crowbar_apps_start","detail":r#"{"id":"chromium.desktop","link":"https://example.org"}"#,
                    "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}]
            }]
        })).unwrap());
    });
    let (_, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let labels: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
    assert!(labels.contains(&"Collapse Allow this action?"), "{labels:?}");
    assert!(
        labels.contains(&"Allow once") && labels.contains(&"Reject"),
        "{labels:?}"
    );
}

#[gpui::test]
fn a_long_permission_warning_cannot_push_refusal_or_stop_out_of_reach(cx: &mut TestAppContext) {
    let lines = "This rule applies to other commands using the same executable.\n".repeat(16);
    for label in [
        format!("Always allow\n{lines}"),
        format!("Allow for this project {}", lines.replace('\n', " ")),
        format!("Allow for this project {}", "example/".repeat(120)),
    ] {
        check_request(
            cx,
            json!({"request":"ask","kind":"command","state":"waiting","title":"Run a command",
            "detail":"git diff --stat",
            "answers":[{"answer":"once","name":"Allow once"},{"answer":"always","name":label},
                {"answer":"no","name":"Reject"},{"answer":"never","name":"Always reject"}]}),
            &[
                "answer:ask:once",
                "answer:ask:always",
                "answer:ask:no",
                "answer:ask:never",
                "stop",
                "send",
            ],
        );
    }
}

#[gpui::test]
fn a_scoped_decision_shows_the_scope_once_and_keeps_the_full_accessible_name(cx: &mut TestAppContext) {
    let label = "Allow git diff in this folder for the rest of this session";
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&monitoring_thread(json!([{
            "request":"ask","kind":"command","state":"waiting","title":"Run a command",
            "detail":"git diff --stat","answers":[{"answer":"once","name":"Allow once"},
                {"answer":"always","name":label},{"answer":"no","name":"Reject"},{"answer":"never","name":"Always reject"}]
        }]))).unwrap());
    });
    let (_, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    for height in [720., 480.] {
        win.simulate_resize(size(px(360.), px(height)));
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.role() == gpui::Role::Button && n.label() == Some(label))
        );
        assert_eq!(win.debug_bounds("permission-warning").is_some(), height < 620.);
        assert_eq!(
            win.debug_bounds("decision-caption:Allow as shown").is_some(),
            height < 620.
        );
    }
}

#[gpui::test]
fn the_entire_command_can_be_reviewed_before_answering_a_long_request(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let command = format!("{}printf 'last line'  ", "printf 'one line'\n".repeat(449));
    model.update(cx, |m, _| {
        let request = json!([{
            "request":"ask","kind":"command","state":"waiting","title":"Run a command","detail":command,
            "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
        }]);
        m.agent
            .handle_event(parse_agent_event(&monitoring_thread(request)).unwrap());
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    focus_request_details(win);
    let bottom = |win: &mut gpui::VisualTestContext| {
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let area = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == tree.focus)
            .unwrap()
            .1
            .bounds()
            .unwrap();
        assert!(tree.nodes.iter().any(|(_, n)| n.label() == Some(command.as_str())));
        let scale = win.update(|w, _| f64::from(w.scale_factor()));
        let bounds = win.debug_bounds("requested-command").unwrap();
        assert!(bounds.size.height >= px(450. * 18.), "{bounds:?}");
        f64::from(f32::from(bounds.bottom())) * scale - area.y1
    };
    assert!(bottom(win) > 0.);
    win.simulate_keystrokes("end");
    assert!(bottom(win) <= 0.);
    win.simulate_resize(size(px(340.), px(320.)));
    win.simulate_keystrokes("home");
    assert!(bottom(win) > 0.);
    win.simulate_keystrokes("end");
    assert!(bottom(win) <= 0.);
    assert!(model.read_with(win, |m, _| m.agent.state().turns()[0].requests[0].sending.is_none()));
    win.update(gpui::Window::simulate_next_frame);
    win.simulate_keystrokes("alt-2");
    assert!(
        model.read_with(win, |m, _| m.agent.state().turns()[0].requests[0].sending.as_deref()
            == Some("no"))
    );
}

pub(super) fn focus_request_details(win: &mut gpui::VisualTestContext) {
    let nodes = crowbar_ui::capture_window_tree(win).unwrap().nodes.len();
    for _ in 0..nodes {
        win.simulate_keystrokes("shift-tab");
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        if tree
            .nodes
            .iter()
            .any(|(id, n)| *id == tree.focus && n.label() == Some("Request details"))
        {
            return;
        }
    }
    panic!("request details were not reachable by keyboard");
}

#[gpui::test]
fn a_warning_can_be_read_to_the_end_by_keyboard_before_rejecting(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for (width, height, separator) in [
        (213., 133., "\n"),
        (213., 133., " "),
        (360., 720., "\n"),
        (360., 720., " "),
        (340., 320., "\n"),
        (340., 384., " "),
    ] {
        let model = child_drawer(cx);
        let warning = format!(
            "Allow during this session{separator}{}Review each rule.",
            "This rule also covers other commands. ".repeat(36)
        );
        let request = json!([{"request":"ask","kind":"command","state":"waiting","title":"Run a command",
        "detail":"git diff --stat","answers":[{"answer":"once","name":"Allow once"},
            {"answer":"always","name":warning},{"answer":"no","name":"Reject"}]}]);
        model.update(cx, |m, _| {
            m.agent
                .handle_event(parse_agent_event(&monitoring_thread(request)).unwrap());
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(width), px(height)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        focus_request_details(win);
        let position = |win: &mut gpui::VisualTestContext| {
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            assert!(tree.nodes.iter().any(|(_, n)| n.label() == Some(warning.as_str())));
            let area = tree
                .nodes
                .iter()
                .find(|(id, n)| *id == tree.focus && n.label() == Some("Request details"))
                .unwrap()
                .1
                .bounds()
                .unwrap();
            let scale = win.update(|w, _| f64::from(w.scale_factor()));
            let bottom = win.debug_bounds("permission-warning").unwrap().bottom();
            f64::from(f32::from(bottom)) * scale - area.y1
        };
        assert!(position(win) > 0.);
        win.simulate_keystrokes("end");
        assert!(position(win) <= 0.);
        assert!(model.read_with(win, |m, _| m.agent.state().turns()[0].requests[0].sending.is_none()));
        win.update(gpui::Window::simulate_next_frame);
        win.simulate_keystrokes("alt-3");
        assert!(
            model.read_with(win, |m, _| m.agent.state().turns()[0].requests[0].sending.as_deref()
                == Some("no")),
            "rejection unavailable at {width} by {height}, {separator:?}"
        );
    }
}

#[gpui::test]
fn a_short_drawer_keeps_approval_choices_and_stop_reachable(cx: &mut TestAppContext) {
    check_request(
        cx,
        json!({"request":"ask","kind":"command","state":"waiting","title":"Run a command",
            "detail":"printf 'Another line'\n".repeat(30),
            "answers":[{"answer":"once","name":"Allow once"},{"answer":"always","name":"Always allow"},{"answer":"no","name":"Reject"}]}),
        &["answer:ask:once", "answer:ask:always", "answer:ask:no", "stop", "send"],
    );
}

#[gpui::test]
fn a_narrow_question_keeps_previous_submit_and_stop_reachable(cx: &mut TestAppContext) {
    check_request(
        cx,
        json!({"request":"ask","kind":"question","state":"waiting","title":"Scope",
            "questions":[{"id":"when","prompt":"When?"},{"id":"which","prompt":"Which checks?",
                 "options":[{"id":"backup","label":"Backup"},{"id":"retry","label":"Retry"}]}]}),
        &["previous-question", "submit-answer", "stop"],
    );
}

#[test]
fn the_command_and_its_choices_follow_the_text_size() {
    let (mut cx, model) = super::large_text_drawer(child_drawer);
    model.update(&mut cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&monitoring_thread(json!([{
                "request":"ask","kind":"command","state":"waiting","detail":"printf HARBOR",
                "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
            }])))
            .unwrap(),
        );
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    for height in [480., 960.] {
        win.simulate_resize(size(px(360.), px(height)));
        let mut previous = None;
        for text in [11, 13, 20] {
            model.update(win, |m, cx| {
                m.themes.as_mut().unwrap().active.text_size = super::text_size(text);
                cx.notify();
            });
            win.update(|w, _| w.refresh());
            win.run_until_parked();
            let command = win.debug_bounds("requested-command").unwrap().size.height;
            let answer = view.read_with(win, |v, _| {
                v.frame
                    .borrow()
                    .controls
                    .iter()
                    .find(|(key, _, _)| key == "answer:ask:once")
                    .unwrap()
                    .1
                    .size
                    .height
            });
            let p = view.read_with(win, AgentSurface::palette);
            let cramped = height < 560.;
            assert_eq!(
                p.text_size(),
                super::text_size(if cramped { text.min(13) } else { text })
            );
            assert_eq!(command, p.mono.line(18.) + px(12.), "{text} at {height}");
            if let Some(prev_answer) = previous.replace(answer) {
                assert!(
                    answer >= prev_answer && (text != 20 || cramped != (answer > prev_answer)),
                    "{text} at {height}: {answer:?} after {prev_answer:?}"
                );
            }
        }
    }
}

#[test]
fn a_harness_warning_leaves_the_requested_command_and_all_answers_reachable() {
    let (mut cx, model) = super::large_text_drawer(child_drawer);
    let warning = "Always allow\nA later command could run without asking.";
    model.update(&mut cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","working":true,"turns":[{
                    "turn":1,"state":"working","message":"Check the output",
                    "requests":[{"request":"ask","kind":"command","state":"waiting","title":"Run a command",
                        "detail":"printf HARBOR","answers":[
                            {"answer":"once","name":"Allow once"},{"answer":"always","name":warning},
                            {"answer":"no","name":"Reject"},{"answer":"never","name":"Always reject"}]}]
                }]
            }))
            .unwrap(),
        );
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    for (width, height) in [(340., 320.), (340., 384.), (360., 480.), (360., 720.), (427., 960.)] {
        win.simulate_resize(size(px(width), px(height)));
        for draft in [String::new(), "A line of a draft.\n".repeat(6)] {
            win.update(|_, cx| {
                view.read(cx)
                    .input
                    .clone()
                    .update(cx, |input, cx| input.set_text(draft, cx));
            });
            win.run_until_parked();
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            assert!(
                tree.nodes
                    .iter()
                    .any(|(_, n)| n.role() == gpui::Role::Button && n.label() == Some(warning))
            );
            let scale = win.update(|w, _| f64::from(w.scale_factor()));
            let details = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some("Request details"))
                .unwrap()
                .1
                .bounds()
                .unwrap();
            assert!(
                details.height() >= 36. * scale,
                "{details:?} at {width} × {height}, scale {scale}"
            );
            if height < 620. {
                let note = win.debug_bounds("permission-warning").unwrap();
                assert!(
                    f64::from(f32::from(note.bottom())) * scale <= details.y1,
                    "{note:?} outside {details:?}"
                );
            }
            view.read_with(win, |v, _| {
                let frame = v.frame.borrow();
                let bounds = |key: &str| frame.controls.iter().find(|(id, _, _)| id == key).unwrap().1;
                let stop = bounds("stop");
                assert!(stop.bottom() <= px(height), "{stop:?}");
                for key in ["once", "always", "no", "never"] {
                    let b = bounds(&format!("answer:ask:{key}"));
                    assert!(
                        b.left() >= px(0.)
                            && b.right() <= px(width)
                            && f64::from(f32::from(b.top())) * scale >= details.y1
                            && b.bottom() <= stop.top(),
                        "{key}: {b:?} at {width} × {height}"
                    );
                }
            });
        }
    }
}

fn window_request(m: &mut crate::model::Model, kind: &str, personal: bool, state: &str, answer: Option<&str>) {
    use crate::compositor::{Client, Snapshot, Workspace};
    let terminal = |address: &str| Client {
        class: "foot".into(),
        title: "foot".into(),
        address: address.into(),
        workspace: Workspace { id: 2 },
        ..Default::default()
    };
    let requested = Client {
        thread: (!personal).then(|| "other".into()),
        ..terminal("0xab")
    };
    let snapshot = Snapshot {
        connected: true,
        workspace: 2,
        active: terminal("0x1"),
        clients: vec![terminal("0x1"), requested],
        ..Default::default()
    };
    m.snapshot = snapshot.clone();
    m.agent.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot,
        displays: vec![],
    });
    m.agent.handle_event(
        parse_agent_event(&json!({
            "reply":"resumed","thread":"parent","working":true,"turns":[{
                "turn":1,"state":"working","message":"Read the map terminal",
                "acts":[{"act":"text","kind":"other","title":"crowbar_read_terminal","state":"working","at":0}],
                "share_requests":[{"request":"read","kind":kind,"target":"0X00AB",
                    "label":"foot — Field Maps","state":state,"answer":answer}]
            }]
        }))
        .unwrap(),
    );
}

#[test]
fn a_window_request_can_be_checked_before_sharing_and_explains_how_long_use_lasts() {
    for (kind, personal) in [("window", true), ("use_window", true), ("use_window", false)] {
        let (mut cx, model) = super::large_text_drawer(child_drawer);
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        model.update(&mut cx, |m, _| {
            window_request(m, kind, personal, "waiting", None);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
        for (width, height) in [(340., 320.), (360., 480.), (427., 936.)] {
            win.simulate_resize(size(px(width), px(height)));
            win.run_until_parked();
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let names: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
            assert_eq!(names.contains(&"Show window"), personal, "{names:?}");
            assert!(names.contains(&"Allow in thread"), "{names:?}");
            if !personal {
                continue;
            }
            assert!(
                names
                    .iter()
                    .any(|s| s.contains("Terminal") && s.contains("Workspace 2")),
                "{names:?}"
            );
            let scale = win.update(|w, _| f64::from(w.scale_factor()));
            let viewport = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some("Request details"))
                .unwrap()
                .1
                .bounds()
                .unwrap();
            if kind == "use_window" {
                let scope = tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some("The Agent can read this terminal and run commands."))
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap();
                assert!(
                    scope.y1 <= viewport.y1,
                    "{scope:?} outside {viewport:?} at {width}×{height}"
                );
            }
            let show = view.read_with(win, |v, _| {
                let frame = v.frame.borrow();
                let bounds = |key: &str| frame.controls.iter().find(|(id, _, _)| id == key).unwrap().1;
                let show = bounds("show-window:read");
                assert!(
                    show.left() >= px(0.) && show.right() <= px(width) && show.size.height >= px(24.),
                    "{show:?}"
                );
                assert!(
                    f64::from(f32::from(show.bottom())) * scale <= viewport.y1,
                    "{show:?} outside {viewport:?}"
                );
                for action in ["once", "allowance", "no"] {
                    let button = bounds(&format!("share-answer:read:{action}"));
                    assert!(
                        button.top() >= show.bottom() && button.bottom() <= px(height),
                        "{show:?}, {button:?}"
                    );
                }
                show
            });
            win.simulate_mouse_move(show.center(), None, Default::default());
            win.executor().advance_clock(std::time::Duration::from_millis(800));
            win.run_until_parked();
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            assert!(
                win.debug_bounds("Tip: Show this window without sharing it. Press Super+L to return.")
                    .is_none()
            );
            if height > 800. {
                assert!(names.contains(&"Terminal text requested"), "{names:?}");
                assert!(!names.iter().any(|s| s.contains("crowbar_read_terminal")), "{names:?}");
            }
            let hint = win.debug_bounds("window-return-shortcut").unwrap();
            let detail = win.debug_bounds("window-share-detail").unwrap();
            assert!(
                hint.left() >= detail.right() && hint.bottom() <= show.bottom(),
                "{hint:?} {detail:?} {show:?}"
            );
        }
        if personal {
            let pending = model.read_with(win, |m, _| m.agent.pending_ask().unwrap());
            model.update(win, |m, _| m.snapshot.locked = true);
            super::click_drawer_control(&view, win, "show-window:read");
            assert!(model.read_with(win, |m, _| m.agent.pending_ask().is_some() && m.agent.drawer_up()));
            model.update(win, |m, _| m.snapshot.locked = false);
            super::focus_button(win, "Show window");
            win.simulate_keystrokes("enter");
            model.read_with(win, |m, _| {
                assert!(!m.agent.drawer_up());
                assert_eq!(m.agent.pending_ask(), Some(pending));
                assert!(m.agent.active_use_allowances().is_empty());
                assert!(m.agent.active_visual_allowances().is_empty());
                assert!(m.agent.active_live_turn_uses().is_empty());
            });
        }
    }
}

#[test]
fn sending_a_share_decision_names_the_choice_without_claiming_it_succeeded() {
    use crate::agent::types::{RequestState, RequestView, ShareRequest, TurnState, share_request_view};
    for kind in [
        "clipboard",
        "selection",
        "window",
        "display",
        "use_window",
        "use_display",
    ] {
        let mut req = ShareRequest {
            id: "read".into(),
            kind: kind.into(),
            target: None,
            label: None,
            hears: None,
            desktop_sound: false,
            state: RequestState::Waiting,
            answer: None,
            sending: None,
            error: None,
        };
        let once = if req.is_use() {
            "Allowing this turn…"
        } else {
            "Sharing once…"
        };
        for (key, label) in [
            ("no", "Declining…"),
            ("once", once),
            ("allowance", "Allowing in thread…"),
        ] {
            req.sending = Some(key.into());
            assert_eq!(
                share_request_view(&TurnState::Working, &req),
                RequestView::Sending(label.into()),
                "{kind} {key}"
            );
        }
    }
}

#[test]
fn declining_a_window_request_keeps_the_target_and_choices_in_place() {
    for (width, height) in [(340., 320.), (360., 480.), (427., 936.)] {
        let (mut cx, model) = super::large_text_drawer(child_drawer);
        cx.update(crate::ui::bind_keys);
        model.update(&mut cx, |m, _| window_request(m, "use_window", true, "waiting", None));
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        let buttons = |win: &mut gpui::VisualTestContext| {
            view.read_with(win, |v, _| {
                let frame = v.frame.borrow();
                ["once", "allowance", "no"].map(|choice| {
                    frame
                        .controls
                        .iter()
                        .find(|(key, _, _)| *key == format!("share-answer:read:{choice}"))
                        .unwrap()
                        .1
                })
            })
        };
        let before = buttons(win);
        let workspace = win.debug_bounds("window-share-detail").unwrap();
        super::click_drawer_control(&view, win, "share-answer:read:no");
        model.read_with(win, |m, _| {
            let turn = &m.agent.state().turns()[0];
            assert_eq!(turn.share_requests[0].sending.as_deref(), Some("no"));
        });
        assert_eq!(buttons(win), before, "buttons moved in {width}×{height}");
        assert_eq!(win.debug_bounds("window-share-detail"), Some(workspace));
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let names: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
        assert!(names.contains(&"Declining…"), "{names:?}");
        for label in ["Show window", "Use this turn", "Allow in thread", "Not now"] {
            assert!(
                tree.nodes
                    .iter()
                    .any(|(_, n)| n.label() == Some(label) && n.is_disabled()),
                "{label}: {names:?}"
            );
        }
    }
}

#[gpui::test]
fn a_settled_share_names_its_original_target_even_if_a_different_window_is_there(cx: &mut TestAppContext) {
    for (state, answer, outcome) in [
        ("answered", Some("no"), "Not shared"),
        ("answered", Some("once"), "Allowed for one turn"),
        ("answered", Some("allowance"), "Allowed for this thread"),
        ("withdrawn", None, "Withdrawn"),
    ] {
        let model = child_drawer(cx);
        model.update(cx, |m, _| window_request(m, "use_window", true, state, answer));
        let (_, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(936.)));
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let names: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
        let expected = format!("Window access · Terminal — Field Maps · {outcome}");
        assert!(names.contains(&expected.as_str()), "{names:?}");
        assert!(
            !names
                .iter()
                .any(|label| label.contains("wants to use") || label.contains("Workspace 2")),
            "{names:?}"
        );
    }
}

#[test]
fn a_short_share_prompt_identifies_the_window_before_consent() {
    let (mut cx, model) = super::large_text_drawer(child_drawer);
    model.update(&mut cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","working":true,"turns":[{
                    "turn":1,"state":"working","message":"Check the output",
                    "share_requests":[{"request":"share","kind":"window","target":"0x3",
                        "label":"Terminal — ~/Code/notes","state":"waiting"}]
                }]
            }))
            .unwrap(),
        );
        m.agent
            .handle_intent(AgentIntent::SharesChanged(vec![crate::compositor::ShareAllowance {
                thread: "parent".into(),
                kind: "window".into(),
                target: Some("0x2".into()),
                turn_only: false,
            }]));
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    for (width, height) in [(340., 320.), (340., 384.), (360., 480.)] {
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let viewport = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Request details"))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        let scale = win.update(|w, _| f64::from(w.scale_factor()));
        let detail = win.debug_bounds("window-share-detail").unwrap();
        assert!(
            f64::from(f32::from(detail.bottom())) * scale <= viewport.y1,
            "{detail:?} outside {viewport:?}"
        );
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.label() == Some("The Agent wants to capture Terminal — ~/Code/notes."))
        );
        view.read_with(win, |v, _| {
            let frame = v.frame.borrow();
            assert!(
                frame.thread_area.unwrap().size.height >= px(20.),
                "{:?} at {height}",
                frame.thread_area
            );
            for id in [
                "share-answer:share:once",
                "share-answer:share:allowance",
                "share-answer:share:no",
                "stop",
            ] {
                let bounds = frame.controls.iter().find(|(name, _, _)| name == id).unwrap().1;
                assert!(
                    bounds.top() >= detail.bottom() && bounds.bottom() <= px(height),
                    "{bounds:?}"
                );
            }
        });
    }
}

#[test]
fn a_short_drawer_shows_the_first_option_and_its_explanation() {
    let (mut cx, model) = super::large_text_drawer(child_drawer);
    model.update(&mut cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&json!({
            "reply":"resumed","thread":"parent","working":true,"turns":[{
                "turn":1,"state":"working","message":"Prepare the backup",
                "requests":[{"request":"ask","kind":"question","state":"waiting",
                    "answers":[{"answer":"no","name":"Skip"}],
                    "questions":[{"id":"when","prompt":"When?"},{"id":"which","header":"Safeguards","prompt":"Which safeguards should be enabled by default?","multi_select":true,
                        "options":[{"id":"retry","label":"Retry backoff","description":"Exponential backoff on transient I/O errors."},
                            {"id":"log","label":"Dead-letter log"}]}]}]
            }]
        })).unwrap());
        m.agent.handle_intent(AgentIntent::DraftChanged("Tomorrow".into()));
        m.agent.handle_intent(AgentIntent::QuestionAdvance { request: "ask".into() });
        assert_eq!(m.agent.pending_question().unwrap().question_index, 1);
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    for (width, height, whole_option) in [
        (340., 320., true),
        (340., 384., true),
        (360., 480., true),
        (213., 133., false),
    ] {
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let bounds = |name| {
            tree.nodes
                .iter()
                .find(|(_, node)| node.label() == Some(name))
                .unwrap()
                .1
                .bounds()
                .unwrap()
        };
        let viewport = bounds("Request details");
        let scale = win.update(|w, _| f64::from(w.scale_factor()));
        let choice = win.debug_bounds("first-question-option").unwrap();
        view.read_with(win, |v, _| {
            let frame = v.frame.borrow();
            for id in ["previous-question", "submit-answer", "stop"] {
                let target = frame.controls.iter().find(|(name, _, _)| name == id).unwrap().1;
                assert!(
                    f64::from(f32::from(target.top())) * scale >= viewport.y1
                        && target.bottom() <= px(height)
                        && target.left() >= px(0.)
                        && target.right() <= px(width),
                    "{id} {target:?} at {height}"
                );
            }
        });
        let labels: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
        assert!(labels.contains(&"Collapse Question · Safeguards"), "{labels:?}");
        assert!(!labels.contains(&"Waiting for you"), "{labels:?}");
        if !whole_option {
            let title = bounds("Collapse Question · Safeguards");
            let decline = bounds("Decline to answer");
            assert!(
                title.width() >= 96. * scale && title.x1 < decline.x0 && decline.x1 <= f64::from(width) * scale,
                "heading {title:?}, decline {decline:?}"
            );
            assert!(viewport.height() >= 30. * scale, "{viewport:?}");
            let field = tree
                .nodes
                .iter()
                .find(|(_, n)| n.role() == gpui::Role::MultilineTextInput)
                .unwrap()
                .1
                .bounds()
                .unwrap();
            assert!(
                field.width() >= 106. * scale && field.y0 >= viewport.y1 && field.y1 <= f64::from(height) * scale,
                "{field:?}"
            );
            continue;
        }
        assert!(
            f64::from(f32::from(choice.top())) * scale >= viewport.y0
                && f64::from(f32::from(choice.bottom())) * scale <= viewport.y1,
            "{choice:?} outside {viewport:?}"
        );
    }
}

#[gpui::test]
fn revisiting_a_multi_select_question_shows_which_answers_will_be_sent(cx: &mut TestAppContext) {
    use super::projects::{deliver, has};
    use gpui::{Focusable, Role};
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 133., false, cx));
    win.simulate_resize(size(px(213.), px(133.)));
    let mut request = day_question("When?");
    request["turns"][0]["requests"][0]["questions"] = json!([
        {"id":"day","prompt":"When?"},
        {"id":"sizes","prompt":"Which sizes?","multi_select":true,
            "options":[{"id":"s","label":"Small"},{"id":"xl","label":"Extra large"}]}
    ]);
    deliver(&view, win, request);
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Tomorrow");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    win.simulate_keystrokes("alt-2");
    win.run_until_parked();
    super::click_drawer_control(&view, win, "previous-question");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let q = v.model.read(cx).agent.pending_question().unwrap();
        assert_eq!(q.selected_options, ["Extra large"]);
        assert!(!q.sending);
    });
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let summary = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Status && n.label() == Some("Selected · Extra large"))
        .expect("the selection is summarized on return")
        .1
        .bounds()
        .expect("the summary is on screen");
    let scale = win.update(|w, _| f64::from(w.scale_factor()));
    let input = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::MultilineTextInput)
        .unwrap()
        .1
        .bounds()
        .unwrap();
    assert!(
        summary.height() >= 14. * scale && summary.y1 <= input.y0,
        "{summary:?} above {input:?}"
    );
    win.simulate_keystrokes("alt-1");
    win.run_until_parked();
    assert!(has(win, Role::Status, "2 selected · Extra large, Small"));
    win.simulate_input("A custom size");
    win.run_until_parked();
    assert!(!has(win, Role::Status, "2 selected · Extra large, Small"));
    win.simulate_keystrokes("ctrl-a backspace");
    win.run_until_parked();
    assert!(has(win, Role::Status, "2 selected · Extra large, Small"));
}

#[gpui::test]
fn a_focused_option_has_room_for_its_description_above_the_answer_box(cx: &mut TestAppContext) {
    use gpui::{Focusable, Role};
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 133., false, cx));
    win.simulate_resize(size(px(213.), px(133.)));
    let mut request = day_question("Which size?");
    request["turns"][0]["requests"][0]["questions"][0]["options"] = json!([
        {"id":"xl","label":"Extra large","description":"An outside wall"}
    ]);
    super::projects::deliver(&view, win, request);
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_keystrokes("shift-tab shift-tab");
    win.run_until_parked();
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let option = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(option.1.label(), Some("Extra large"));
    let clip = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Group && n.label() == Some("Request details"))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    let target = win.debug_bounds("first-question-option").unwrap();
    win.update(|w, _| {
        let row = target.scale(w.scale_factor());
        assert!(
            f64::from(row.top().0) >= clip.y0
                && f64::from(row.bottom().0) <= clip.y1
                && !w
                    .painted_quads()
                    .iter()
                    .any(|q| q.background.as_solid().is_none() && q.bounds.intersects(&row)),
            "{row:?} in {clip:?}"
        );
    });
}

#[gpui::test]
fn a_draft_in_a_question_keeps_the_answer_button_short_while_typing(cx: &mut TestAppContext) {
    use super::projects::{control_bounds, deliver};
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let heights = [
        "Dear gardeners, Bring seeds. The volunteers",
        "Dear gardeners,\n\nBring seeds.\n\nThe volunteers",
    ]
    .map(|prompt| {
        let model = child_drawer(cx);
        let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 760., false, cx));
        win.simulate_resize(size(px(760.), px(820.)));
        let mut thread = day_question(prompt);
        let mut request = thread["turns"][0]["requests"][0].take();
        thread["turns"][0]["requests"] = json!([]);
        deliver(&view, win, thread);
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep my note");
        request["event"] = json!("request");
        request["thread"] = json!("parent");
        request["turn"] = json!(1);
        deliver(&view, win, request);
        control_bounds(&view, win, "answer-question").unwrap().size.height
    });
    assert_eq!(heights[0], heights[1]);
}

#[gpui::test]
fn a_draft_in_a_question_takes_one_line_when_collapsed(cx: &mut TestAppContext) {
    let heights = [
        "Dear gardeners, bring seeds.",
        "Dear gardeners,\n\nBring seeds.\n\nThe volunteers",
    ]
    .map(|prompt| {
        let model = child_drawer(cx);
        model.update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":"parent","working":true,
                    "turns":[{"turn":1,"state":"working","message":"Draft an invitation.",
                        "requests":[{"request":"review","kind":"question","state":"waiting","title":prompt,
                            "questions":[{"id":"q-1","header":"Draft","prompt":prompt,"options":[
                                {"id":"option-1","label":"Keep the draft"},{"id":"option-2","label":"Make it shorter"}
                            ]}]}]}]
                }))
                .unwrap(),
            );
            m.agent.handle_intent(AgentIntent::AskToggleCollapsed);
            assert!(m.agent.pending_question().unwrap().collapsed);
        });
        let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 760., false, cx));
        win.simulate_resize(size(px(760.), px(820.)));
        win.run_until_parked();
        view.read_with(win, |v, _| {
            v.frame
                .borrow()
                .controls
                .iter()
                .find(|(id, _, _)| id == "pending-question-toggle:review")
                .unwrap()
                .1
                .size
                .height
        })
    });
    assert_eq!(heights[0], heights[1]);
}

#[test]
fn a_draft_in_a_question_can_be_read_in_full_before_choosing() {
    use crowbar_theme::builtin::{nullkeel_dark, nullkeel_light};
    use gpui::{Focusable, Role, Toggled};
    let prompt = format!(
        "Dear gardeners,\n\n{}\n\nThe Maple Street volunteers\n\nKeep the invitation?",
        "Bring seeds to the library on Saturday at 10 am. ".repeat(19)
    );
    for theme in [nullkeel_dark(), nullkeel_light()] {
        let (mut cx, model) = super::large_text_drawer(child_drawer);
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        model.update(&mut cx, |m, _| {
            let mut catalog = crate::theme_catalog::showing(&theme);
            catalog.active.text_size = super::text_size(20);
            m.themes = Some(catalog);
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":"parent","working":true,
                    "turns":[{"turn":1,"state":"working","message":"Draft an invitation.",
                        "acts":[{"act":"time","kind":"command","title":"Print the time","state":"done",
                            "detail":"Saturday at 10 am","at":0}],
                        "requests":[{"request":"review","kind":"question","state":"waiting","title":prompt,
                            "questions":[{"id":"q-1","header":"Draft","prompt":prompt,"options":[
                                {"id":"option-1","label":"Keep the draft"},{"id":"option-2","label":"Make it shorter"}
                            ]}]}]}]
                }))
                .unwrap(),
            );
        });
        let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(720.)));
        win.run_until_parked();
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        focus_request_details(win);
        win.simulate_keystrokes("home");
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.role() == Role::Label && n.label() == Some(&prompt) && n.value() == Some(&prompt)),
            "the complete question is available to a reader"
        );
        let area = tree
            .nodes
            .iter()
            .find(|(id, n)| *id == tree.focus && n.label() == Some("Request details"))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        let scale = win.update(|w, _| f64::from(w.scale_factor()));
        let screen = |value: gpui::Pixels| f64::from(f32::from(value)) * scale;
        let text = win.debug_bounds("pending-question-text").unwrap();
        let mut last = screen(text.top());
        assert!(
            last >= area.y0 && last < area.y1 && screen(text.bottom()) > area.y1,
            "{text:?} in {area:?}"
        );
        assert!(
            screen(text.left()) >= area.x0 && screen(text.right()) <= area.x1,
            "{text:?} in {area:?}"
        );
        let read_to_end = (0..48).any(|_| {
            win.simulate_keystrokes("pagedown");
            win.run_until_parked();
            let current = win.debug_bounds("pending-question-text").unwrap();
            let top = screen(current.top());
            assert!(top < last && last - top <= area.height(), "{last} to {top} in {area:?}");
            last = top;
            screen(current.bottom()) <= area.y1
        });
        assert!(read_to_end);
        win.simulate_keystrokes("end");
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        for choice in ["Keep the draft", "Make it shorter"] {
            let option = &tree.nodes.iter().find(|(_, n)| n.label() == Some(choice)).unwrap().1;
            let bounds = option.bounds().unwrap();
            assert!(bounds.y0 >= area.y0 && bounds.y1 <= area.y1);
            assert_eq!(option.toggled(), Some(Toggled::False));
        }
        view.read_with(win, |v, cx| {
            assert!(
                v.model
                    .read(cx)
                    .agent
                    .pending_question()
                    .unwrap()
                    .selected_options
                    .is_empty()
            );
        });
    }
}

#[gpui::test]
fn a_long_question_scrolls_by_keyboard_without_selecting_an_option(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let options: Vec<_> = (1..=14)
        .map(|id| json!({"id":id.to_string(),"label":format!("Step {id}")}))
        .collect();
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","working":true,
                "turns":[{"turn":1,"state":"working","message":"Check the changes",
                    "requests":[{"request":"ask","kind":"question","state":"waiting",
                        "questions":[{"id":"which","prompt":"Which step?","options":options}]}]}]
            }))
            .unwrap(),
        );
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    for (width, height) in [(360., 480.), (340., 320.), (213., 133.)] {
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        focus_request_details(win);
        for (key, label) in [("end", "Step 14"), ("home", "Step 1")] {
            win.simulate_keystrokes(key);
            win.run_until_parked();
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let area = tree
                .nodes
                .iter()
                .find(|(id, n)| *id == tree.focus && n.label() == Some("Request details"))
                .expect("the scrollable request can be focused")
                .1
                .bounds()
                .unwrap();
            let option = &tree.nodes.iter().find(|(_, n)| n.label() == Some(label)).unwrap().1;
            let bounds = option.bounds().unwrap();
            assert!(
                bounds.y0 >= area.y0 && bounds.y1 <= area.y1,
                "{label} {bounds:?} in {area:?}"
            );
            assert_eq!(option.toggled(), Some(gpui::Toggled::False));
        }
        for step in 1..=14 {
            win.simulate_keystrokes("tab");
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let area = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Request details"))
                .unwrap()
                .1
                .bounds()
                .unwrap();
            let focused = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
            let label = format!("Step {step}");
            assert_eq!(focused.label(), Some(label.as_str()));
            let b = focused.bounds().unwrap_or_else(|| panic!("{label} is out of view"));
            assert!(b.y0 >= area.y0 && b.y1 <= area.y1, "{label} {b:?} outside {area:?}");
            assert_eq!(focused.toggled(), Some(gpui::Toggled::False));
            if step == 1 || step == 14 {
                super::repeat_and_release(win, if step == 1 { "enter" } else { "space" });
                view.read_with(win, |v, cx| {
                    assert!(v.question_advance_task.is_none());
                    assert!(
                        v.model
                            .read(cx)
                            .agent
                            .pending_question()
                            .unwrap()
                            .selected_options
                            .is_empty()
                    );
                });
            }
        }
    }
}

pub(super) fn compact_permission(share: bool) -> Value {
    let mut thread = monitoring_thread(json!([]));
    thread["turns"][0]["acts"] = json!([]);
    if share {
        thread["turns"][0]["share_requests"] = json!([{"request":"ask","kind":"clipboard","state":"waiting"}]);
    } else {
        thread["turns"][0]["requests"] = json!([{
            "request":"ask","kind":"command","state":"waiting","detail":"printf JETTY",
            "answers":[{"answer":"once","name":"Allow once"},{"answer":"always","name":"Always allow"},
                {"answer":"no","name":"Reject"}]
        }]);
    }
    thread
}

#[test]
fn the_smallest_drawer_separates_the_request_from_typing_and_stop() {
    use super::projects::control_bounds;
    use gpui::Focusable;
    for share in [false, true] {
        let (mut cx, model) = super::large_text_drawer(child_drawer);
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        model.update(&mut cx, |m, _| {
            m.agent
                .handle_event(parse_agent_event(&compact_permission(share)).unwrap());
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 133., false, cx));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep this note");
        for (width, height) in [
            (213., 133.),
            (256., 160.),
            (320., 200.),
            (340., 240.),
            (360., 299.),
            (340., 320.),
        ] {
            win.simulate_resize(size(px(width), px(height)));
            win.run_until_parked();
            let scale = win.update(|w, _| f64::from(w.scale_factor()));
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let field = tree
                .nodes
                .iter()
                .find(|(_, n)| n.role() == gpui::Role::MultilineTextInput)
                .unwrap()
                .1
                .bounds()
                .unwrap();
            let details = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some("Request details"))
                .unwrap()
                .1
                .bounds()
                .unwrap();
            let (prefix, scope) = if share {
                ("share-answer", "allowance")
            } else {
                ("answer", "always")
            };
            let mut controls = vec![];
            for name in ["once", scope, "no"] {
                let id = format!("{prefix}:ask:{name}");
                let b = control_bounds(&view, win, &id).unwrap();
                assert!(
                    b.left() >= px(0.)
                        && b.right() <= px(width)
                        && b.size.width >= px(24.)
                        && b.size.height >= px(24.)
                        && b.top() >= px(0.)
                        && b.bottom() <= px(height)
                        && f64::from(f32::from(b.top())) * scale >= details.y1 - 1.
                        && f64::from(f32::from(b.bottom())) * scale <= field.y0 + 1.,
                    "{id} at {width} × {height}, {b:?}, details {details:?}, input {field:?}"
                );
                controls.push(b);
            }
            for name in ["stop", "send"] {
                let b = control_bounds(&view, win, name).unwrap();
                assert!(b.bottom() <= px(height) && b.right() <= px(width), "{name} {b:?}");
                assert!(
                    f64::from(f32::from(b.left())) * scale >= field.x1 - 1.
                        || f64::from(f32::from(b.top())) * scale >= field.y1 - 1.
                );
                controls.push(b);
            }
            for (index, b) in controls.iter().enumerate() {
                assert!(
                    controls[..index].iter().all(|other| !other.intersects(b)),
                    "{controls:?}"
                );
            }
            assert!(
                field.width() >= 106. * scale && field.height() >= 26. * scale,
                "Input {field:?}"
            );
            assert!(
                details.height() >= 24. * scale && details.y0 >= 0.,
                "Details {details:?}, {controls:?}, {field:?}, {width} × {height}, share {share}"
            );
            if !share {
                let command = win.debug_bounds("requested-command").unwrap();
                assert!(
                    f64::from(f32::from(command.bottom())) * scale <= details.y1 + 1.,
                    "{command:?} in {details:?}"
                );
            }
        }
        win.simulate_resize(size(px(213.), px(133.)));
        win.run_until_parked();
        win.simulate_input(" here");
        win.run_until_parked();
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "Keep this note here");
            assert!(m.agent.pending_ask().is_some());
        });
    }
}

#[gpui::test]
fn short_command_choices_keep_their_scope_and_do_not_cover_the_command(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    check_short_scopes(cx, model);
}

#[test]
fn short_command_choices_fit_with_the_interface_font() {
    let (mut cx, model) = super::large_text_drawer(child_drawer);
    check_short_scopes(&mut cx, model);
}

fn check_short_scopes(cx: &mut TestAppContext, model: gpui::Entity<crate::model::Model>) {
    use super::projects::control_bounds;
    for choices in [
        vec![("once", "Allow for this session"), ("no", "Decline")],
        vec![("once", "Allow for this turn"), ("no", "Decline")],
        vec![("once", "Allow once"), ("no", "Decline"), ("cancel", "Cancel turn")],
        vec![
            ("once", "Allow once"),
            ("always", "Allow git diff in this folder"),
            ("no", "Reject"),
            ("never", "Always reject"),
        ],
    ] {
        let mut event = compact_permission(false);
        event["turns"][0]["requests"][0]["answers"] = Value::Array(
            choices
                .iter()
                .map(|(key, label)| json!({"answer":key,"name":label}))
                .collect(),
        );
        model.update(cx, |m, _| m.agent.handle_event(parse_agent_event(&event).unwrap()));
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 133., false, cx));
        win.simulate_resize(size(px(213.), px(133.)));
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let command = win.debug_bounds("requested-command").unwrap();
        let cases = choices.len();
        for (key, label) in choices {
            let b = control_bounds(&view, win, &format!("answer:ask:{key}"))
                .unwrap_or_else(|| panic!("{label} is clipped in {cases} choices"));
            assert!(
                b.top() >= command.bottom() && b.right() <= px(213.),
                "{b:?} for {label}, command {command:?}"
            );
            assert!(
                tree.nodes
                    .iter()
                    .any(|(_, node)| node.role() == gpui::Role::Button && node.label() == Some(label))
            );
        }
    }
}

#[gpui::test]
fn a_clipped_decision_cannot_be_answered_by_shortcut(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        m.agent
            .handle_event(parse_agent_event(&compact_permission(false)).unwrap());
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 133., false, cx));
    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    for (height, painted, answer) in [
        (60., true, None),
        (106., true, None),
        (133., false, None),
        (133., true, Some("no")),
    ] {
        win.simulate_resize(size(px(213.), px(height)));
        win.run_until_parked();
        if painted {
            win.update(gpui::Window::simulate_next_frame);
        }
        win.simulate_keystrokes("alt-3");
        win.run_until_parked();
        model.read_with(win, |m, _| {
            assert_eq!(
                m.agent.state().turns()[0].requests[0].sending.as_deref(),
                answer,
                "height {height}, painted {painted}"
            );
        });
    }
}

#[gpui::test]
fn high_display_scale_keeps_the_command_choices_and_followup_inside_the_drawer(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","working":true,"instance":"work",
                "model":"gpt-6.1-terra","effort":"medium","mode":"workspace-write+automatic+network+no-tmp",
                "turns":[{"turn":1,"state":"working","message":"Check the changes","requests":[{
                    "request":"ask","kind":"command","state":"waiting","title":"Run a command",
                    "detail":"echo PROJECT_REQUEST_OK","answers":[
                        {"answer":"once","name":"Allow once"},{"answer":"always","name":"Always allow"},
                        {"answer":"no","name":"Reject"}]}]}]
            }))
            .unwrap(),
        );
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    for height in [320., 349., 384., 427., 480.] {
        win.simulate_resize(size(px(340.), px(height)));
        for draft in [String::new(), "An unsent line\n".repeat(6)] {
            win.update(|_, cx| {
                view.read(cx)
                    .input
                    .clone()
                    .update(cx, |input, cx| input.set_text(draft, cx));
            });
            win.run_until_parked();
            let command = win.debug_bounds("requested-command").unwrap();
            let warning = win.debug_bounds("permission-warning").unwrap();
            let composer = win.debug_bounds("composer-surround").unwrap();
            let model_label = win.debug_bounds("composer-model").unwrap();
            let effort = win.debug_bounds("composer-effort").unwrap();
            let mode = win.debug_bounds("composer-access").unwrap();
            assert!(
                model_label.size.width >= px(32.)
                    && model_label.right() <= effort.left()
                    && effort.right() <= mode.left()
                    && mode.size.width >= px(32.),
                "Model {model_label:?}, effort {effort:?}, access {mode:?} at {height}"
            );
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let details = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some("Request details"))
                .unwrap()
                .1
                .bounds()
                .unwrap();
            let scale = win.update(|w, _| f64::from(w.scale_factor()));
            let field = tree
                .nodes
                .iter()
                .find(|(_, n)| n.role() == gpui::Role::MultilineTextInput)
                .unwrap()
                .1
                .bounds()
                .unwrap();
            let line = model.read_with(win, |m, _| f32::from(crate::composer::box_height(1, m.palette())));
            assert!(
                field.height() >= f64::from(line) * scale && field.width() >= 108. * scale,
                "Input {field:?} at {height}"
            );
            assert!(
                details.height() >= 30. * scale
                    && details.y0 >= 0.
                    && f64::from(f32::from(command.bottom())) * scale <= details.y1 + 1.,
                "Command {command:?} outside {details:?} at {height}"
            );
            assert!(composer.bottom() <= px(height), "Composer {composer:?} at {height}");
            assert!(
                f64::from(f32::from(warning.bottom())) * scale <= details.y1 + 1.,
                "Warning {warning:?} outside {details:?} at {height}"
            );
            view.read_with(win, |v, _| {
                let frame = v.frame.borrow();
                let bounds = |key: &str| frame.controls.iter().find(|(id, _, _)| id == key).unwrap().1;
                let heading = bounds("pending-ask-toggle:ask");
                let menu = bounds("message-menu:1:message");
                let area = frame.thread_area.unwrap();
                assert!(
                    menu.top() >= area.top() && menu.bottom() <= area.bottom(),
                    "Last message control {menu:?} in {area:?} at {height}"
                );
                let mut controls = Vec::new();
                for id in [
                    "picker",
                    "mode",
                    "attach-files",
                    "reference-files",
                    "share-clipboard",
                    "share-window",
                    "share-use",
                    "stop",
                    "send",
                ] {
                    let b = bounds(id);
                    assert!(
                        composer.contains(&b.origin)
                            && b.right() <= composer.right()
                            && b.bottom() <= composer.bottom(),
                        "{id} {b:?} in {composer:?} at {height}"
                    );
                    for (other, area) in &controls {
                        assert!(!b.intersects(area), "{id} {b:?} overlaps {other} {area:?} at {height}");
                    }
                    controls.push((id, b));
                }
                assert!(heading.top() >= bounds("close").bottom() && heading.bottom() <= command.top());
                for id in ["answer:ask:once", "answer:ask:always", "answer:ask:no", "stop", "send"] {
                    let b = bounds(id);
                    assert!(
                        b.left() >= px(0.)
                            && b.right() <= px(340.)
                            && b.top() >= command.bottom()
                            && b.bottom() <= px(height)
                            && b.size.height >= px(24.),
                        "{id}: {b:?} at {height}"
                    );
                    if id.starts_with("answer:") {
                        assert!(b.bottom() <= composer.top());
                    }
                }
            });
            assert!(model.read_with(win, |m, _| m.agent.pending_ask().is_some()));
        }
    }
}

#[gpui::test]
fn a_permission_arriving_over_a_slash_list_keeps_the_menu_and_composer_usable(cx: &mut TestAppContext) {
    use super::projects::{control_bounds, deliver};
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for height in [320., 384., 480., 720., 960.] {
        let model = child_drawer(cx);
        model.update(cx, |m, _| {
            m.agent
                .handle_event(parse_agent_event(&monitoring_thread(json!([]))).unwrap());
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
        win.simulate_resize(size(px(360.), px(height)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("/");
        win.run_until_parked();
        let first = model.read_with(win, |m, _| m.agent.menu().unwrap().items[0].id.clone());
        assert!(control_bounds(&view, win, &first).is_some());
        let request = json!({"event":"request","thread":"parent","turn":1,"request":"ask","kind":"command",
            "state":"waiting","title":"Run a command","detail":"git diff --stat",
            "answers":[{"answer":"once","name":"Allow once"},{"answer":"always","name":"Always allow"},{"answer":"no","name":"Reject"}]});
        deliver(&view, win, request);
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let input = win.debug_bounds("composer-surround").unwrap();
        assert!(model.read_with(win, |m, _| m.agent.menu().is_some()
            && m.agent.state().waiting()
            && m.agent.current_draft() == "/"));
        let command = control_bounds(&view, win, &first);
        assert!(
            command.is_some_and(|b| b.top() >= px(0.) && b.bottom() <= input.top() && b.size.height >= px(24.))
                && input.bottom() <= px(height),
            "{height}: {command:?} and {input:?}"
        );
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        let review = control_bounds(&view, win, "menu-review-request").unwrap();
        assert!(review.top() >= px(0.) && review.bottom() <= command.unwrap().top() && review.size.height >= px(24.));
        assert!(control_bounds(&view, win, "answer:ask:once").is_none());
        win.simulate_keystrokes("alt-1");
        assert!(
            model.read_with(win, |m, _| m.agent.state().turns()[0].requests[0].sending.is_none()
                && m.agent.current_draft() == "/")
        );
        win.simulate_keystrokes("escape");
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        assert!(model.read_with(win, |m, _| m.agent.menu().is_none()
            && m.agent.current_draft() == "/"
            && m.agent.state().waiting()));
        for control in ["answer:ask:once", "answer:ask:no", "stop", "send"] {
            let bounds = control_bounds(&view, win, control).unwrap();
            assert!(
                bounds.top() >= px(0.) && bounds.bottom() <= px(height),
                "{height}: {control} {bounds:?}"
            );
        }
    }
}

#[gpui::test]
fn opening_a_slash_menu_over_a_permission_cannot_answer_it_even_before_repaint(cx: &mut TestAppContext) {
    use super::projects::control_bounds;
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for activation in ["shortcut", "click", "review", "keyboard"] {
        let model = child_drawer(cx);
        model.update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&monitoring_thread(json!([{
                    "request":"ask","kind":"command","state":"waiting","detail":"printf HARBOR",
                    "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
                }])))
                .unwrap(),
            );
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
        win.simulate_resize(size(px(427.), px(864.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        let allow = control_bounds(&view, win, "answer:ask:once").unwrap().center();
        if matches!(activation, "shortcut" | "click") {
            model.update(win, |m, _| {
                m.agent.handle_intent(AgentIntent::DraftChanged("/".into()));
            });
            if activation == "shortcut" {
                win.simulate_keystrokes("alt-1");
            } else {
                win.simulate_click(allow, Default::default());
            }
        } else {
            win.simulate_input("/");
            win.run_until_parked();
            assert!(control_bounds(&view, win, "answer:ask:once").is_none());
            if activation == "review" {
                super::click_drawer_control(&view, win, "menu-review-request");
            } else {
                super::focus_button(win, "Review waiting request");
                super::press_and_hold(win, "enter");
            }
            win.update(|w, cx| assert!(view.read(cx).decision_focus().unwrap().heading.is_focused(w)));
            assert!(control_bounds(&view, win, "answer:ask:once").is_some());
        }
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "/");
            assert!(m.agent.state().turns()[0].requests[0].sending.is_none(), "{activation}");
        });
    }
}

#[gpui::test]
fn a_recordings_card_says_every_sound_it_is_to_have_whatever_is_shared_already(cx: &mut TestAppContext) {
    let desktop = "everything the desktop plays, calls included";
    let microphone = "your microphone, which is asked for next";
    let sounds = [
        ((false, false), "ithout sound.".to_owned()),
        ((true, false), format!("ith {desktop}.")),
        ((false, true), format!("ith {microphone}.")),
        ((true, true), format!("ith {desktop}, and {microphone}.")),
    ];
    let cards = [
        ("record_window", "0x00ab", "Record window?", "Terminal — Workspace 2"),
        ("record_display", "DP-1", "Record display?", "DP-1"),
        ("record_sound", "DP-1", "Record desktop sound?", "DP-1"),
    ];
    for (((hears_desktop, hears_microphone), sound), (kind, target, heading, what)) in sounds
        .iter()
        .flat_map(|sound| cards.iter().map(move |card| (sound, card)))
    {
        for missing in [false, true] {
            let asks_for_sound = *kind == "record_sound";
            if (missing && !hears_desktop) || (asks_for_sound && !missing) {
                continue;
            }
            let model = child_drawer(cx);
            model.update(cx, |m, _| {
                window_request(m, "window", true, "waiting", None);
                m.agent.handle_event(
                    parse_agent_event(&json!({
                        "event":"share-request","thread":"parent","turn":1,"request":"read","kind":kind,"target":target,
                        "label":target,"hears":{"desktop":hears_desktop,"microphone":hears_microphone},
                        "desktop_sound":missing,"state":"waiting"
                    }))
                    .unwrap(),
                );
            });
            for (width, height) in [(340., 320.), (427., 936.)] {
                let (view, win) = cx
                    .add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
                win.simulate_resize(size(px(width), px(height)));
                win.run_until_parked();
                let at = format!("{kind}, {sound}, missing {missing}, {width}x{height}");
                let tree = crowbar_ui::capture_window_tree(win).unwrap();
                let names: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
                let told = format!("The Agent wants to record {what}, w{sound}");
                let heard = format!("W{sound}");
                assert!(names.contains(&heard.as_str()), "{at}: no {heard:?} in {names:?}");
                for name in [*heading, &told, "Record once", "Allow in thread", "Not now"] {
                    assert!(
                        names.iter().any(|label| label.contains(name)),
                        "{at}: no {name:?} in {names:?}"
                    );
                }
                let choices = view.read_with(win, |v, _| {
                    let frame = v.frame.borrow();
                    let answers = frame
                        .controls
                        .iter()
                        .filter(|(id, _, _)| id.starts_with("share-answer:read:"));
                    answers.map(|(_, bounds, _)| *bounds).collect::<Vec<_>>()
                });
                assert_eq!(choices.len(), 3, "{at}");
                for choice in &choices {
                    assert!(
                        choice.bottom() <= px(height) && choice.right() <= px(width),
                        "{at}: {choice:?}"
                    );
                }
            }
        }
    }
}

/// A launcher service that opens what it is given, and tells what that was.
fn launcher_that_opens() -> (
    crate::launcher_client::LauncherClient,
    std::sync::mpsc::Receiver<serde_json::Value>,
) {
    use std::io::{BufRead, Write};
    let folder = tempfile::tempdir().unwrap();
    let socket = folder.path().join("launcher");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let (told, given) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _folder = folder;
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            std::io::BufReader::new(&stream).read_line(&mut line).unwrap();
            let _ = told.send(serde_json::from_str(&line).unwrap());
            let _ = writeln!(&stream, r#"{{"ok":true}}"#);
        }
    });
    (crate::launcher_client::LauncherClient::with_socket(socket), given)
}

#[gpui::test]
fn a_threads_recording_opens_from_its_turn_and_its_sound_can_be_taken_back(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let act = |state: &str, detail: serde_json::Value| {
        parse_agent_event(&json!({
            "event":"act","thread":"parent","turn":1,"act":"rec","kind":crowbar_protocol::lever::RECORDING_ACT,
            "title":"Recording Files","state":state,"at":0,"detail":detail.to_string()
        }))
        .unwrap()
    };
    let heard = json!({ "heard_ms": 42_900, "silent": false, "lost": false });
    let path = "/home/p/recording.mp4";
    for (state, detail, button) in [
        ("working", json!({ "what": "Files" }), None),
        ("done", json!({ "what": "Files" }), None),
        (
            "done",
            json!({ "what": "Files", "path": path, "length_ms": 42_900, "desktop_sound": heard }),
            Some("Open recording, Recorded Files · 0:42 · desktop sound"),
        ),
        (
            "done",
            json!({ "what": "Files", "path": path, "length_ms": 42_900 }),
            Some("Open recording, Recorded Files · 0:42 · no sound"),
        ),
        (
            "done",
            json!({ "what": "Files", "path": path }),
            Some("Open recording, Recorded Files"),
        ),
    ] {
        let model = child_drawer(cx);
        let (launcher, given) = launcher_that_opens();
        model.update(cx, |m, _| {
            m.launcher_client = launcher;
            window_request(m, "window", true, "answered", Some("once"));
            m.agent.handle_event(act(state, detail.clone()));
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(936.)));
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let offers = tree.nodes.iter().filter(|(_, node)| {
            node.role() == gpui::Role::Button && node.label().is_some_and(|label| label.starts_with("Open recording"))
        });
        let offers: Vec<_> = offers.filter_map(|(_, node)| node.label()).collect();
        assert_eq!(offers, button.into_iter().collect::<Vec<_>>(), "{state} {detail}");
        let Some(button) = button else {
            continue;
        };
        win.update(|w, cx| w.focus(&gpui::Focusable::focus_handle(&view.read(cx).input, cx), cx));
        for by_key in [false, true] {
            if by_key {
                super::focus_button(win, button);
                win.simulate_keystrokes("space");
            } else {
                super::click_drawer_control(&view, win, "viewer-inspect:rec");
            }
            win.run_until_parked();
            let request = given.recv_timeout(std::time::Duration::from_secs(30)).unwrap();
            assert_eq!(
                request,
                json!({"op": "inspect_viewer", "presentation": {"open": {"paths": [path], "page": null, "at": null}}}),
                "by key {by_key}"
            );
            win.run_until_parked();
        }
        assert!(given.try_recv().is_err(), "it opens twice");
        let holds = |held: bool, win: &mut gpui::VisualTestContext| {
            model.update(win, |m, _| {
                let allowances = held.then(|| crate::compositor::ShareAllowance {
                    thread: "parent".into(),
                    kind: "desktop_sound".into(),
                    target: None,
                    turn_only: false,
                });
                m.agent
                    .handle_intent(AgentIntent::SharesChanged(allowances.into_iter().collect()));
            });
            view.update(win, |_, cx| cx.notify());
            win.run_until_parked();
            view.read_with(win, |v, _| {
                v.frame
                    .borrow()
                    .controls
                    .iter()
                    .any(|(id, _, _)| id == "share-sound-off")
            })
        };
        assert!(!holds(false, win) && holds(true, win), "the allowance is not shown");
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes.iter().any(|(_, node)| node.role() == gpui::Role::Button
                && node.label() == Some("Stop sharing: Record desktop sound")),
            "what ends the share has no name"
        );
        let effects = model.update(win, |m, _| {
            m.agent
                .handle_intent(AgentIntent::Action(crate::drawer::ThreadAction::ClearDesktopSoundShare))
        });
        assert!(effects.iter().any(|effect| matches!(
            effect,
            crate::agent::AgentEffect::RevokeShare { thread, kind: Some(crate::compositor::ShareKind::DesktopSound), target: None, token: None }
                if thread == "parent"
        )));
    }
}
