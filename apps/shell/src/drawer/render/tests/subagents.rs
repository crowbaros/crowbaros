// SPDX-License-Identifier: MIT
use super::{
    child_drawer, click_drawer_control, focus_button, focus_button_matching,
    projects::{control_bounds, deliver, deliver_event, has},
    text_size,
};
use crate::agent::{
    AgentEvent, CommandSender,
    types::{AgentCommand, SubagentTarget},
};
use crate::drawer::AgentSurface;
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::json;
use std::sync::mpsc::Receiver;

fn drawer(
    cx: &mut TestAppContext,
    width: f32,
) -> (Entity<AgentSurface>, &mut VisualTestContext, Receiver<AgentCommand>) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
    let model = child_drawer(cx);
    let (tx, rx) = CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent_tx = Some(tx);
        let mut themes = crate::theme_catalog::fallback(false, None).saved.catalog;
        themes.active.text_size = text_size(20);
        m.themes = Some(themes);
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., width, false, cx));
    win.simulate_resize(size(px(width), px(840.)));
    deliver(
        &view,
        win,
        json!({"reply":"resumed","thread":"parent","title":"Indexes","working":true,
        "turns":[{"turn":1,"message":"Check both books.","state":"working","answer":"","subagents":[
            {"subagent":"group","title":"Survey","state":"working","started":100,"order":1},
            {"subagent":"red","title":"Check red","state":"working","started":101,"order":2,"parent":"group",
             "controls":{"run":2,"steer":false,"stop":true,"reason":"This reader can’t take messages."}},
            {"subagent":"blue","title":"Check blue","state":"working","started":102,"order":3,"parent":"group",
             "messages":[{"role":"prompt","text":"Read blue.","order":0},{"role":"answer","text":"Checking.","order":4}],
             "controls":{"run":3,"steer":true,"stop":true}}
        ]}]}),
    );
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    (view, win, rx)
}

fn controls(rx: &Receiver<AgentCommand>) -> Vec<(SubagentTarget, Option<String>)> {
    rx.try_iter()
        .filter_map(|command| match command {
            AgentCommand::ControlSubagent { target, text } => Some((target, text)),
            AgentCommand::Stop { .. } | AgentCommand::Send { .. } => panic!("targeted the parent"),
            _ => None,
        })
        .collect()
}

fn focus_input(win: &mut VisualTestContext, view: &Entity<AgentSurface>) {
    for _ in 0..32 {
        if win.update(|w, cx| view.read(cx).subagent_input_focused(w, cx)) {
            return;
        }
        win.simulate_keystrokes("shift-tab");
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
    }
    panic!("Shift+Tab did not reach the subagent’s message box");
}

#[gpui::test]
fn native_subagent_waiting_reader_keeps_its_indent_badge_and_seconds(cx: &mut TestAppContext) {
    for width in [360., 1024.] {
        let (view, win, _rx) = drawer(cx, width);
        let now = crate::agent::unix_now();
        deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":"parent","working":true,
            "turns":[{"turn":1,"message":"Review","state":"working","subagents":[
                {"subagent":"group","title":"Survey","state":"working","started":now-10800,"order":1},
                {"subagent":"red","parent":"group","title":"Check the first volume","state":"working","started":now-7245,"order":2}
            ],"requests":[{"request":"read","subagent":"red","kind":"permission",
                "title":"Read chapter","state":"waiting","answers":[{"answer":"once","name":"Allow once"}]}]}]}),
        );
        let group = control_bounds(&view, win, "subagent:group").unwrap();
        let row = control_bounds(&view, win, "subagent:red").unwrap();
        assert_eq!(row.origin.x - group.origin.x, px(16.), "{width}");
        let scale = f64::from(win.update(|w, _| w.scale_factor()));
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let mut labels = tree.nodes.iter().filter_map(|(_, node)| {
            let rect = node.bounds()?;
            (node.role() == Role::Label
                && rect.y0 / scale >= f64::from(f32::from(row.origin.y)) - 1.
                && rect.y1 / scale <= f64::from(f32::from(row.bottom())) + 1.)
                .then_some((node.label()?, rect))
        });
        let (_, badge) = labels.clone().find(|(text, _)| *text == "Waiting for you").unwrap();
        let (text, timer) = labels.find(|(text, _)| text.starts_with("2h ")).unwrap();
        assert!(text.ends_with('s'), "{text} at {width}");
        let interface = view.read_with(win, |v, cx| v.palette(cx).interface);
        let needed = text_size::shaped(
            &view,
            win,
            text,
            interface.px(crate::drawer::style::SMALL).into(),
            gpui::FontWeight::NORMAL,
        );
        assert!(
            timer.width() / scale + 1. >= f64::from(needed),
            "{text} clipped at {timer:?}"
        );
        assert!(
            badge.width() > 0. && badge.x1 / scale <= f64::from(f32::from(row.right())) + 1.,
            "{badge:?} outside {row:?}"
        );
        assert!(
            badge.x1 <= timer.x0 || badge.y1 <= timer.y0,
            "{badge:?} overlaps {timer:?}"
        );
        assert!(
            timer.x1 / scale <= f64::from(f32::from(row.right())) + 1.,
            "{timer:?} outside {row:?}"
        );
    }
}

#[gpui::test]
fn native_subagent_keyboard_stop_leaves_sibling_and_parent_working(cx: &mut TestAppContext) {
    for width in [360., 1024.] {
        let (view, win, rx) = drawer(cx, width);
        focus_button_matching(win, "red reader", |label| label.contains("Check red"));
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert!(has(win, Role::Status, "This reader can’t take messages."));
        assert!(control_bounds(&view, win, "subagent-message").is_none());
        assert!(control_bounds(&view, win, "subagent-send").is_none());
        focus_button(win, "Stop");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let target = SubagentTarget {
            thread: "parent".into(),
            id: "red".into(),
            run: 2,
        };
        assert_eq!(controls(&rx), [(target.clone(), None)]);
        deliver_event(
            &view,
            win,
            AgentEvent::SubagentControlled {
                target,
                message: false,
                error: None,
            },
        );
        deliver(
            &view,
            win,
            json!({"event":"subagent","thread":"parent","turn":1,"subagent":"red","title":"Check red","state":"stopped","started":101,"ended":120}),
        );
        assert!(control_bounds(&view, win, "subagent-stop").is_none());
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.open_subagent_showing(), None);
            let (turn, other) = agent.state().find_subagent("blue").unwrap();
            assert!(other.state.is_working() && matches!(turn.state, crate::agent::types::TurnState::Working));
            assert_eq!(other.parent.as_deref(), Some("group"));
        });
        click_drawer_control(&view, win, "subagent:group");
        assert!(has(
            win,
            Role::Status,
            "This harness hasn’t enabled Stop or messages for this subagent."
        ));
        for control in ["subagent-stop", "subagent-message", "subagent-send"] {
            assert!(control_bounds(&view, win, control).is_none());
        }
    }
}

#[gpui::test]
fn native_subagent_messages_keep_their_own_draft_and_answer_offsets(cx: &mut TestAppContext) {
    for width in [360., 1024.] {
        let (view, win, rx) = drawer(cx, width);
        win.simulate_input("Parent draft");
        win.run_until_parked();
        click_drawer_control(&view, win, "subagent:blue");
        focus_input(win, &view);
        win.simulate_input("Check the map.");
        win.run_until_parked();
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let target = SubagentTarget {
            thread: "parent".into(),
            id: "blue".into(),
            run: 3,
        };
        assert_eq!(controls(&rx), [(target.clone(), Some("Check the map.".into()))]);
        win.simulate_input(" Later.");
        win.run_until_parked();
        deliver_event(
            &view,
            win,
            AgentEvent::SubagentControlled {
                target: target.clone(),
                message: true,
                error: None,
            },
        );
        deliver(
            &view,
            win,
            json!({"event":"subagent-text","thread":"parent","turn":1,"subagent":"blue","role":"person","text":"Check the map.","order":5}),
        );
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.current_draft(), "Parent draft");
            let (_, sub) = agent.state().find_subagent("blue").unwrap();
            assert_eq!(sub.answered_len(), "Checking.".len());
            assert_eq!(sub.messages.last().unwrap().role, "person");
            assert_eq!(
                v.subagent_input().unwrap().field.read(cx).text(),
                "Check the map. Later."
            );
        });
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        click_drawer_control(&view, win, "subagent:blue");
        focus_input(win, &view);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert_eq!(controls(&rx), [(target.clone(), Some("Check the map. Later.".into()))]);
        deliver_event(
            &view,
            win,
            AgentEvent::SubagentControlled {
                target: target.clone(),
                message: true,
                error: Some("The subagent didn’t take the message.".into()),
            },
        );
        assert!(has(win, Role::Alert, "The subagent didn’t take the message."));
        focus_input(win, &view);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert_eq!(controls(&rx), [(target.clone(), Some("Check the map. Later.".into()))]);
        deliver_event(
            &view,
            win,
            AgentEvent::SubagentControlled {
                target,
                message: true,
                error: None,
            },
        );
        view.read_with(win, |v, cx| {
            assert!(v.subagent_input().unwrap().field.read(cx).text().is_empty());
        });
    }
}

#[gpui::test]
fn native_subagent_replacement_ignores_a_late_reply_and_stale_keyboard_action(cx: &mut TestAppContext) {
    let (view, win, rx) = drawer(cx, 360.);
    click_drawer_control(&view, win, "subagent:blue");
    focus_input(win, &view);
    win.simulate_input("Check the index.");
    win.run_until_parked();
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let target = SubagentTarget {
        thread: "parent".into(),
        id: "blue".into(),
        run: 3,
    };
    assert_eq!(controls(&rx), [(target.clone(), Some("Check the index.".into()))]);
    deliver(
        &view,
        win,
        json!({"event":"subagent","thread":"parent","turn":1,"subagent":"blue",
        "title":"Check blue","parent":"group","state":"working","controls":{"run":4,"steer":true,"stop":true}}),
    );
    focus_input(win, &view);
    win.simulate_input("Check chapter two.");
    win.run_until_parked();
    deliver_event(
        &view,
        win,
        AgentEvent::SubagentControlled {
            target: target.clone(),
            message: true,
            error: Some("A reply to the old message.".into()),
        },
    );
    assert!(!has(win, Role::Alert, "A reply to the old message."));
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.action(crate::agent::ThreadAction::StopSubagent(target.clone()), w, cx);
        });
    });
    win.run_until_parked();
    assert!(controls(&rx).is_empty());
    click_drawer_control(&view, win, "subagent-send");
    assert_eq!(
        controls(&rx),
        [(SubagentTarget { run: 4, ..target }, Some("Check chapter two.".into()))]
    );
    assert!(win.update(|w, cx| view.read(cx).subagent_input_focused(w, cx)));
}
