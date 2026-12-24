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
        click_drawer_control(view, win, "project-heading:site");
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

                if keyboard {
                    show_threads(&view, win);
                    arrow_to_row(win, "Monday");
                    win.simulate_keystrokes("enter");
                    win.run_until_parked();
                } else {
                    show_threads(&view, win);
                    click_drawer_control(&view, win, "thread:child");
                }
                let case = format!("{width} keyboard {keyboard} answered {answered}");
                assert_eq!(open_thread(&view, win).as_deref(), Some("child"), "{case}");
                receive(
                    &view,
                    win,
                    resumed("child", json!({"turn":1,"message":"When?","state":"done"})),
                );
                view.read_with(win, |v, cx| {
                    assert!(v.model.read(cx).agent.state().can_send(), "{case}");
                });

                if keyboard {
                    win.simulate_keystrokes("ctrl-n");
                    win.run_until_parked();
                } else {
                    click_drawer_control(&view, win, "new-thread");
                }
                assert_eq!(open_thread(&view, win), None, "{case}");
                view.read_with(win, |v, cx| {
                    assert!(!v.model.read(cx).agent.state().list_view(), "{case}");
                });

                if !answered {
                    for message in saved("confirming") {
                        receive(&view, win, message);
                    }
                    assert_eq!(open_thread(&view, win), None, "the answer pulls nobody back: {case}");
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
