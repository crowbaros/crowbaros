use super::click_drawer_control;
use super::forks::{arrow_to_row, drawer, receive};
use crate::drawer::AgentSurface;
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

const TEXT: &str = "How is it going?";
const READ_LATER: &str = "The Agent will read this when the current step ends";

fn send_follow_up(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_keystrokes("ctrl-a backspace");
    win.simulate_input(TEXT);
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let (sending, text) = view.read_with(win, |v, cx| {
        (
            v.model.read(cx).agent.state().sending(),
            v.input.read(cx).text().clone(),
        )
    });
    assert!(sending);
    assert_eq!(text, TEXT, "the text stays until Lever has saved it");
}

fn open_thread(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> Option<String> {
    view.read_with(win, |v, cx| {
        let state = v.model.read(cx).agent.state();
        (!state.list_view())
            .then(|| state.thread().map(str::to_owned))
            .flatten()
    })
}

fn show_threads(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    win.simulate_keystrokes("ctrl-l");
    win.run_until_parked();
    let shown = |v: &AgentSurface| v.frame.borrow().controls.iter().any(|(id, _, _)| id == "thread:child");
    if !view.read_with(win, |v, _| shown(v)) {
        click_drawer_control(view, win, "project-disclosure:site");
    }
}

fn go_to(view: &Entity<AgentSurface>, win: &mut VisualTestContext, keyboard: bool, (thread, title): (&str, &str)) {
    show_threads(view, win);
    if keyboard {
        arrow_to_row(win, title);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
    } else {
        click_drawer_control(view, win, &format!("thread:{thread}"));
    }
}

fn saved(state: &str) -> [Value; 2] {
    [
        json!({"reply":"queued","thread":"source","turn":3,"queued":"q-1","state":state}),
        json!({"event":"queued","thread":"source","turn":3,"queued":"q-1","text":TEXT,"state":state}),
    ]
}

fn shown(win: &mut VisualTestContext, role: Role, label: &str) -> usize {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .filter(|(_, node)| node.role() == role && node.label() == Some(label))
        .count()
}

fn resumed(thread: &str, turn: Value) -> Value {
    json!({"reply":"resumed","thread":thread,"working":thread == "source","cwd":"/work/site","turns":[turn]})
}

#[gpui::test]
fn every_thread_opens_by_mouse_and_keyboard_while_a_follow_up_waits(cx: &mut TestAppContext) {
    for width in [360., 1024.] {
        for keyboard in [false, true] {
            for answered in [false, true] {
                let (view, win) = drawer(cx, width, "source", Some(2));
                send_follow_up(&view, win);
                if answered {
                    for message in saved("confirming") {
                        receive(&view, win, message);
                    }
                    assert_eq!(shown(win, Role::Status, READ_LATER), 1);
                    let text = view.read_with(win, |v, cx| v.input.read(cx).text().clone());
                    assert_eq!(text, "", "the box is ready for the next message");
                }

                let case = format!("{width} keyboard {keyboard} answered {answered}");
                let opened = |thread: &str| resumed(thread, json!({"turn":1,"message":"When?","state":"done"}));
                go_to(&view, win, keyboard, ("child", "Monday"));
                assert_eq!(open_thread(&view, win).as_deref(), Some("child"), "{case}");
                if answered {
                    receive(&view, win, opened("child"));
                    view.read_with(win, |v, cx| {
                        assert!(v.model.read(cx).agent.state().can_send(), "{case}");
                    });
                } else {
                    go_to(&view, win, keyboard, ("source", "Choose a day"));
                    assert_eq!(open_thread(&view, win).as_deref(), Some("source"), "{case}");
                }

                if keyboard {
                    win.simulate_keystrokes("ctrl-n");
                    win.run_until_parked();
                } else {
                    click_drawer_control(&view, win, "new-thread");
                }
                assert_eq!(open_thread(&view, win), None, "{case}");
                view.read_with(win, |v, cx| {
                    let state = v.model.read(cx).agent.state();
                    assert!(!state.list_view() && state.can_send(), "{case}");
                });

                if !answered {
                    for message in saved("confirming") {
                        receive(&view, win, message);
                    }
                    for thread in ["child", "source"] {
                        receive(&view, win, opened(thread));
                    }
                    assert_eq!(open_thread(&view, win), None, "the answers pull nobody back: {case}");
                }
                show_threads(&view, win);
                arrow_to_row(win, "Choose a day");
                win.simulate_keystrokes("enter");
                win.run_until_parked();
                receive(
                    &view,
                    win,
                    resumed(
                        "source",
                        json!({"turn":3,"message":"Check","state":"working",
                            "queued":[{"queued":"q-1","text":TEXT,"state":"confirming"}]}),
                    ),
                );
                assert_eq!(shown(win, Role::Status, READ_LATER), 1, "{case}");
                let text = view.read_with(win, |v, cx| v.input.read(cx).text().clone());
                assert_eq!(text, "", "{case}");
            }
        }
    }
}

#[gpui::test]
fn a_follow_up_moves_to_its_place_once_and_says_when_it_waits_for_a_step(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 430., "source", Some(2));
    receive(
        &view,
        win,
        json!({"event":"act","thread":"source","turn":3,"act":"check","kind":"command","title":"cargo test",
            "state":"working","order":1,"at":13}),
    );
    send_follow_up(&view, win);
    for message in saved("steering") {
        receive(&view, win, message);
    }
    assert_eq!(shown(win, Role::Status, READ_LATER), 1);
    let taken = json!({"event":"steered","thread":"source","turn":3,"queued":"q-1","text":TEXT,"order":2});
    receive(&view, win, taken);
    view.read_with(win, |v, cx| {
        let turn = v.model.read(cx).agent.state().turns().last().unwrap().clone();
        assert!(turn.queued.is_empty(), "it shows once");
        assert_eq!(turn.steered.len(), 1);
        assert!(turn.has_yet_to_read(&turn.steered[0]), "the command still runs");
    });
    assert!(win.debug_bounds("bubble-turn-queued-q-1").is_none());
    receive(
        &view,
        win,
        json!({"event":"text","thread":"source","turn":3,"text":" Almost done."}),
    );
    view.read_with(win, |v, cx| {
        let turn = v.model.read(cx).agent.state().turns().last().unwrap().clone();
        assert!(!turn.has_yet_to_read(&turn.steered[0]), "the Agent went on after it");
    });
}

#[gpui::test]
fn a_command_that_moved_no_longer_holds_the_message_back(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 430., "source", Some(2));
    let act = |state: &str| {
        json!({"event":"act","thread":"source","turn":3,"act":"check","kind":"command","title":"cargo test",
            "state":state,"order":1,"at":13})
    };
    receive(&view, win, act("working"));
    send_follow_up(&view, win);
    for message in saved("confirming") {
        receive(&view, win, message);
    }
    receive(&view, win, act("background"));
    assert_eq!(shown(win, Role::Status, READ_LATER), 1);
    let taken = json!({"event":"steered","thread":"source","turn":3,"queued":"q-1","text":TEXT,"order":2});
    receive(&view, win, taken);
    view.read_with(win, |v, cx| {
        let turn = v.model.read(cx).agent.state().turns().last().unwrap().clone();
        assert!(!turn.has_yet_to_read(&turn.steered[0]), "the Agent has it");
    });
}

#[gpui::test]
fn background_commands_show_new_output_and_distinguish_stop_from_failure(cx: &mut TestAppContext) {
    for (state, expected) in [("stopped", "Stopped"), ("failed", "Failed")] {
        let (view, win) = drawer(cx, 360., "source", Some(2));
        let act = |state: &str, detail: &str| {
            json!({"event":"act","thread":"source","turn":3,"act":"check","kind":"command","title":"python3 build.py",
                "state":state,"detail":detail,"order":1,"at":13})
        };
        receive(&view, win, act("background", "python3 build.py"));
        receive(&view, win, json!({"event":"done","thread":"source","turn":3}));
        let current = |win: &mut VisualTestContext| {
            view.read_with(win, |v, cx| {
                v.model.read(cx).agent.state().turns().last().unwrap().acts[0].clone()
            })
        };
        assert!(!current(win).shows_live_tail());
        receive(&view, win, act("background", "Built 12 pages."));
        assert!(current(win).shows_live_tail());
        receive(&view, win, act(state, "Stopped."));
        let status = crate::agent::types::act_display_status(&crate::agent::TurnState::Done, &current(win));
        assert_eq!(status.label, expected);
        assert_eq!(shown(win, Role::Button, "Stop command"), 0);
    }
}

#[gpui::test]
fn stop_stays_while_a_moved_command_runs_on_after_its_turn(cx: &mut TestAppContext) {
    for width in [360., 1024.] {
        let (view, win) = drawer(cx, width, "source", Some(2));
        let act = |state: &str| {
            json!({"event":"act","thread":"source","turn":3,"act":"check","kind":"command","title":"cargo test",
                "state":state,"order":1,"at":13})
        };
        receive(&view, win, act("working"));
        receive(&view, win, act("background"));
        receive(&view, win, json!({"event":"done","thread":"source","turn":3}));
        assert_eq!(shown(win, Role::Button, "Stop command"), 1, "{width}");
        assert_eq!(shown(win, Role::Status, "Running · cargo test"), 1, "{width}");
        let burst = view.read_with(win, |v, cx| {
            let state = v.model.read(cx).agent.state();
            assert!(state.working() && state.can_send(), "{width}");
            state.turns().last().unwrap().acts[0].clone()
        });
        let shows = crate::agent::types::act_display_status(&crate::agent::TurnState::Done, &burst);
        assert_eq!(shows.label, "In the background");
        receive(&view, win, act("failed"));
        assert_eq!(shown(win, Role::Button, "Stop command"), 0, "{width}");
    }
}

#[gpui::test]
fn a_command_that_will_not_stop_leaves_stop_thread_in_reach(cx: &mut TestAppContext) {
    for width in [360., 1024.] {
        let (view, win) = drawer(cx, width, "source", Some(2));
        let mut job = json!({"event":"act","thread":"source","turn":3,
            "act":"check","kind":"command","title":"cargo test","state":"background"});
        receive(&view, win, job.clone());
        receive(&view, win, json!({"event":"done","thread":"source","turn":3}));
        click_drawer_control(&view, win, "stop-running:check");
        job["detail"] = json!("The harness hasn’t stopped this command. Stop the thread to end all its work.");
        receive(&view, win, job);
        assert_eq!(shown(win, Role::Button, "Stop thread"), 1, "{width}");
        let model = view.read_with(win, |v, _| v.model.clone());
        let (sender, commands) = crate::agent::CommandSender::capture_commands();
        model.update(win, |m, _| m.agent_tx = Some(sender));
        click_drawer_control(&view, win, "stop");
        assert_eq!(
            commands.try_iter().collect::<Vec<_>>(),
            [crate::agent::types::AgentCommand::Stop {
                thread: "source".into(),
                turn: None
            }]
        );
    }
}

#[gpui::test]
fn the_drawer_follows_a_late_server_and_a_helpers_command_even_after_their_turn(cx: &mut TestAppContext) {
    for width in [360., 1024.] {
        let (view, win) = drawer(cx, width, "source", Some(2));
        receive(
            &view,
            win,
            json!({"event":"subagent","thread":"source","turn":3,"subagent":"helper","title":"Tests","state":"done"}),
        );
        receive(&view, win, json!({"event":"done","thread":"source","turn":3}));
        let job = |child: bool, state: &str| {
            let mut event = json!({"event":"act","thread":"source","turn":3,"act":"server","kind":"command","title":"Server on port 8000","state":state});
            if child {
                event["event"] = json!("subagent-act");
                event["subagent"] = json!("helper");
                event["act"] = json!("helper-test");
                event["title"] = json!("cargo test");
            }
            if state == "failed" {
                event["detail"] = json!("Ended with exit code 7.");
            }
            event
        };
        receive(&view, win, job(true, "background"));
        assert_eq!(shown(win, Role::Status, "Running · cargo test"), 1, "{width}");
        assert_eq!(shown(win, Role::Button, "Stop command"), 1, "{width}");
        receive(&view, win, job(false, "background"));
        assert_eq!(shown(win, Role::Status, "2 running"), 1, "{width}");
        assert_eq!(shown(win, Role::Button, "Stop all work in this thread"), 1);
        click_drawer_control(&view, win, "waits");
        assert_eq!(shown(win, Role::Button, "Stop command"), 2);
        let model = view.read_with(win, |v, _| v.model.clone());
        let (sender, commands) = crate::agent::CommandSender::capture_commands();
        model.update(win, |m, _| m.agent_tx = Some(sender));
        click_drawer_control(&view, win, "stop-running:helper-test");
        assert_eq!(
            commands.try_iter().collect::<Vec<_>>(),
            [crate::agent::types::AgentCommand::StopCommand {
                thread: "source".into(),
                act: "helper-test".into()
            },]
        );
        receive(&view, win, job(true, "failed"));
        assert_eq!(shown(win, Role::Status, "Running · Server on port 8000"), 1, "{width}");
        assert_eq!(shown(win, Role::Button, "Stop command"), 1, "{width}");
        receive(&view, win, job(false, "done"));
        assert_eq!(shown(win, Role::Button, "Stop command"), 0, "{width}");
        view.read_with(win, |v, cx| {
            let state = v.model.read(cx).agent.state();
            let helper = &state.turns().last().unwrap().subagents[0];
            assert_eq!(helper.acts[0].detail.as_deref(), Some("Ended with exit code 7."));
            assert!(!state.working());
        });
    }
}

#[gpui::test]
fn running_commands_and_waits_stay_distinct_with_keyboard_access_to_both_stops(cx: &mut TestAppContext) {
    for width in [360., 1024.] {
        let (view, win) = drawer(cx, width, "source", Some(2));
        receive(
            &view,
            win,
            json!({"event":"act","thread":"source","turn":3,"act":"check",
            "kind":"command","title":"cargo test","state":"background"}),
        );
        receive(&view, win, json!({"event":"done","thread":"source","turn":3}));
        receive(
            &view,
            win,
            json!({"reply":"waits","waits":[{
                "wait":"time","thread":"source","on":"time","what":"Check again",
                "repeat":true,"next":4_000_000_000_u64,"set":1,"turns":1,"came":false
            }]}),
        );
        assert_eq!(shown(win, Role::Status, "1 running · 1 waiting"), 1, "{width}");
        win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
        super::focus_button(win, "Show work details");
        super::press_and_hold(win, "space");
        assert_eq!(shown(win, Role::Button, "Hide work details"), 1);
        let command_stop = "Stop command";
        assert_eq!(shown(win, Role::Button, command_stop), 1, "{width}");
        assert_eq!(shown(win, Role::Button, "Stop wait"), 1, "{width}");
        view.read_with(win, |v, _| {
            let visible = crate::drawer::controls_on_display(&v.frame.borrow(), 0.);
            for control in ["waits", "end-wait:time", "stop-running:check"] {
                assert!(visible.iter().any(|c| c.id == control), "{control} at {width}px");
            }
        });
        super::forks::tab_to(win, command_stop);
        let model = view.read_with(win, |v, _| v.model.clone());
        let (sender, commands) = crate::agent::CommandSender::capture_commands();
        model.update(win, |m, _| m.agent_tx = Some(sender));
        super::press_and_hold(win, "space");
        assert_eq!(
            commands.try_iter().collect::<Vec<_>>(),
            [crate::agent::types::AgentCommand::StopCommand {
                thread: "source".into(),
                act: "check".into()
            }],
        );
        assert_eq!(shown(win, Role::Button, "Stop wait"), 1);
        super::focus_button(win, "Stop wait");
        receive(&view, win, json!({"reply":"waits","waits":[]}));
        assert_eq!(shown(win, Role::Status, "Running · cargo test"), 1, "{width}");
        assert_eq!(shown(win, Role::Button, "Stop command"), 1, "{width}");
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w), "{width}"));
        super::focus_button(win, "Stop command");
        receive(
            &view,
            win,
            json!({"event":"act","thread":"source","turn":3,"act":"check",
            "kind":"command","title":"cargo test","state":"done"}),
        );
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w), "{width}"));
        assert_eq!(shown(win, Role::Button, "Stop command"), 0, "{width}");
    }
}

#[gpui::test]
fn a_stop_beside_an_earlier_command_never_selects_the_new_turn(cx: &mut TestAppContext) {
    use crate::agent::controller::{AgentEffect, AgentIntent, ThreadAction};
    use crate::agent::types::AgentCommand;
    for width in [360., 1024.] {
        let (view, win) = drawer(cx, width, "source", Some(2));
        let job = |state| json!({"event":"act","thread":"source","turn":3,"act":"check","kind":"command","title":"cargo test","state":state});
        receive(&view, win, job("background"));
        receive(&view, win, json!({"event":"done","thread":"source","turn":3}));
        receive(
            &view,
            win,
            json!({"event":"message","thread":"source","turn":4,"text":"What changed?"}),
        );
        let model = view.read_with(win, |v, _| v.model.clone());
        let stop = |win: &mut VisualTestContext| {
            model.update(win, |m, _| {
                m.agent
                    .handle_intent(AgentIntent::Action(ThreadAction::StopRunning("check".into())))
            })
        };
        assert_eq!(shown(win, Role::Button, "Stop command"), 1);
        let effects = stop(win);
        assert!(effects.iter().any(|effect| matches!(effect, AgentEffect::SendLeverCommand(AgentCommand::StopCommand {thread, act}) if thread == "source" && act == "check")));
        receive(&view, win, job("done"));
        assert!(!stop(win).iter().any(|effect| matches!(
            effect,
            AgentEffect::SendLeverCommand(AgentCommand::StopCommand { .. } | AgentCommand::Stop { .. })
        )));
        view.read_with(win, |v, cx| {
            assert_eq!(v.model.read(cx).agent.state().current_turn(), Some(4));
        });
    }
}
