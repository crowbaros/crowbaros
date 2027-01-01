use super::{click_drawer_control, drawer_test_model};
use crate::{
    agent::{AgentController, AgentEvent, AgentIntent, ThreadAction, types::StatusInfo, wire::parse_agent_event},
    drawer::{AgentSurface, controls_on_display},
};
use crowbar_actions::time_format::TimeFormat;
use gpui::{Entity, Focusable, MouseButton, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

fn rows(reply: Option<u64>) -> Value {
    json!({"event":"threads","threads":[
        {"thread":"source","title":"Choose a day","cwd":"/work/site","project":"site","turns":3,"last_reply":reply,"working":true},
        {"thread":"child","title":"Monday","cwd":"/work/site","project":"site","turns":1,"last_reply":1,
            "fork":{"thread":"source","point":{"turn":1,"message":"reply"}}}
    ]})
}

pub(super) fn drawer<'a>(
    cx: &'a mut TestAppContext,
    width: f32,
    thread: &str,
    reply: Option<u64>,
) -> (Entity<AgentSurface>, &'a mut VisualTestContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
    let model = drawer_test_model(cx);
    model.update(cx, |m, _| {
        let mut ctrl = AgentController::restore(Default::default(), 12);
        ctrl.handle_event(AgentEvent::Connected {
            status: StatusInfo {
                lever_version: "test".into(),
                harness_started: true,
                harnesses: vec!["Codex".into()],
                harness_ids: vec!["work".into()],
                sign_in: Default::default(),
                free_hosted_models: false,
                models_chosen: true,
                default_mode: None,
                new_thread: Default::default(),
                last_pick: Default::default(),
                settings_error: None,
            },
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        });
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        ctrl.handle_event(parse_agent_event(&rows(reply)).unwrap());
        ctrl.handle_event(
            parse_agent_event(
                &json!({"reply":"projects","projects":[{"id":"site","name":"Site","primary":"/work/site"}]}),
            )
            .unwrap(),
        );
        ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open(thread.into())));
        let mut turns = vec![json!({"turn":1,"message":"When?","answer":"Monday","state":"done","ended":1})];
        if thread == "source" {
            turns.push(json!({"turn":2,"message":"Correction","answer":"Tuesday","state":"done","ended":2}));
            turns.push(json!({"turn":3,"message":"Check","state":"working","answer":"Still looking"}));
        }
        ctrl.handle_event(
            parse_agent_event(
                &json!({"reply":"resumed","thread":thread,"working":thread=="source","cwd":"/work/site","turns":turns}),
            )
            .unwrap(),
        );
        ctrl.handle_intent(AgentIntent::DraftChanged("Keep this draft".into()));
        m.agent = ctrl;
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., width, false, cx));
    win.simulate_resize(size(px(width), px(860.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    (view, win)
}

pub(super) fn receive(view: &Entity<AgentSurface>, win: &mut VisualTestContext, event: Value) {
    win.update(|w, cx| {
        let model = view.read(cx).model.clone();
        let effects = model.update(cx, |m, _| m.agent.handle_event(parse_agent_event(&event).unwrap()));
        view.update(cx, |v, cx| v.apply_effects(effects, Some(w), cx));
        w.refresh();
    });
    win.run_until_parked();
}

pub(super) fn tab_to(win: &mut VisualTestContext, label: &str) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        tree.nodes.iter().any(|_| {
            win.simulate_keystrokes("tab");
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            tree.nodes
                .iter()
                .any(|(id, node)| *id == tree.focus && node.label() == Some(label))
        }),
        "{label}"
    );
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
}

fn activate(win: &mut VisualTestContext, label: &str) {
    tab_to(win, label);
    win.simulate_keystrokes("enter");
    win.run_until_parked();
}

fn check_action(win: &mut VisualTestContext, name: &str, enabled: bool) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let names = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::MenuItem)
        .map(|(_, n)| (n.label().unwrap_or_default(), !n.is_disabled()))
        .collect::<Vec<_>>();
    assert!(names.contains(&(name, enabled)), "{names:?}");
}

fn check_fork(view: &Entity<AgentSurface>, win: &mut VisualTestContext, turn: u64, message: Value) {
    view.read_with(win, |v, cx| {
        let ctrl = &v.model.read(cx).agent;
        assert!(ctrl.render_snapshot().forking, "{:?}", ctrl.state().error());
        assert_eq!(ctrl.current_draft(), "Keep this draft");
    });
    receive(
        view,
        win,
        json!({"reply":"forked","thread":"fresh","key":format!("{:032x}",12),
        "origin":{"thread":"source","point":{"turn":turn,"message":message}}}),
    );
    view.read_with(win, |v, cx| {
        let ctrl = &v.model.read(cx).agent;
        assert_eq!(ctrl.state().thread(), Some("fresh"));
        assert!(ctrl.current_draft().is_empty());
        assert_eq!(ctrl.draft_for("source"), Some("Keep this draft"));
    });
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn ctrl_k_filters_commands_and_pins_the_displayed_reply_even_if_work_finishes(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    win.simulate_keystrokes("ctrl-k f o r k");
    win.run_until_parked();
    check_action(win, "Fork · Through reply 2", true);
    receive(&view, win, rows(Some(3)));
    check_action(win, "Fork · Through reply 2", true);
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    check_fork(&view, win, 2, json!("reply"));
}

#[gpui::test]
fn a_first_reply_is_required_in_both_menus_and_escape_returns_to_the_composer(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", None);
    win.simulate_keystrokes("ctrl-k f o r k enter");
    win.run_until_parked();
    check_action(win, "Fork · No completed reply", false);
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    win.update(|w, cx| {
        let v = view.read(cx);
        assert!(v.navigation().thread_menu.is_none());
        assert!(v.input.focus_handle(cx).is_focused(w));
        assert!(!v.model.read(cx).agent.render_snapshot().forking);
    });
    click_drawer_control(&view, win, "thread-more");
    check_action(win, "Fork · No completed reply", false);
    receive(&view, win, rows(Some(2)));
    check_action(win, "Fork · Through reply 2", true);
    click_drawer_control(&view, win, "fork:source:2");
    check_fork(&view, win, 2, json!("reply"));
}

#[gpui::test]
fn finishing_a_reply_keeps_the_streaming_width_and_line_breaks(cx: &mut TestAppContext) {
    for width in [360., 427., 640.] {
        let (view, win) = drawer(cx, width, "source", Some(2));
        let text = "Follow the shoreline back to the old pier. ".repeat(8);
        receive(
            &view,
            win,
            json!({"event":"text","thread":"source","turn":3,"text":text}),
        );
        let prose = |win: &mut VisualTestContext| {
            view.read_with(win, |v, _| {
                let frame = v.quotes.last_frame.borrow();
                let answer = frame.scope_segments("md-3")[0];
                let breaks = answer.layout.line_layouts()[0].wrap_boundaries().to_vec();
                (answer.bounds.size, breaks)
            })
        };
        let live = prose(win);
        assert!(!live.1.is_empty());
        view.read_with(win, |v, _| {
            assert!(!v.frame.borrow().controls.iter().any(|(id, _, _)| id == "reply-copy:3"));
        });
        receive(&view, win, json!({"event":"done","thread":"source","turn":3}));
        let finished = prose(win);
        assert_eq!(finished.0, live.0);
        assert_eq!(finished.1, live.1);
        click_drawer_control(&view, win, "reply-copy:3");
        assert_eq!(
            win.read_from_clipboard().unwrap().text().unwrap(),
            format!("Still looking{text}")
        );
        click_drawer_control(&view, win, "message-menu:3:reply");
        check_action(win, "Branch from here", true);
        check_action(win, "Copy link", false);
    }
}

#[gpui::test]
fn messages_share_the_right_gutter_and_keep_more_in_the_footer(cx: &mut TestAppContext) {
    for width in [360., 427., 960.] {
        let (view, win) = drawer(cx, width, "source", Some(2));
        for message in [
            "Quick question".to_owned(),
            "Please check the schedule for Monday. ".repeat(5),
        ] {
            receive(
                &view,
                win,
                json!({"reply":"resumed","thread":"source","turns":[
                    {"turn":1,"message":message,"started":1,"answer":"Monday","ended":2,"state":"done","steered":[
                        {"text":"Please check","at":2,"created_at":2}
                    ]}
                ]}),
            );
            let composer = win.debug_bounds("composer-surround").unwrap();
            let bubble = win.debug_bounds("bubble-turn-user-1").unwrap();
            assert!(
                (composer.right() - bubble.right()).abs() <= px(1.),
                "{composer:?} {bubble:?}"
            );
            let control = |win: &mut VisualTestContext, key: &str| {
                view.read_with(win, |v, _| {
                    v.frame.borrow().controls.iter().find(|(id, _, _)| id == key).unwrap().1
                })
            };
            for (point, key, selector) in [
                ("message", "1", "message-time-1"),
                ("steer-0", "1:steer-0", "message-time-1:steer-0"),
            ] {
                let more = control(win, &format!("message-menu:1:{point}"));
                let copy = control(win, &format!("message-copy:{key}"));
                let time = win.debug_bounds(selector).unwrap();
                assert!(
                    more.top() >= bubble.bottom() && (more.center().y - copy.center().y).abs() <= px(1.),
                    "{more:?} {copy:?}"
                );
                assert!(
                    copy.right() <= more.left() && more.right() <= time.left(),
                    "{copy:?} {more:?} {time:?}"
                );
                assert!(
                    (time.right() - composer.right()).abs() <= px(1.),
                    "{time:?} {composer:?}"
                );
            }
        }
    }
}

#[gpui::test]
fn selecting_words_replaces_whole_message_hover_actions_without_moving_the_footer(cx: &mut TestAppContext) {
    use super::projects::control_bounds;
    let (view, win) = drawer(cx, 427., "t-source", Some(2));
    receive(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"t-source","title":"Choose a day","cwd":"/work/site","project":"site","turns":1,"last_reply":1}
        ]}),
    );
    receive(
        &view,
        win,
        json!({"reply":"resumed","thread":"t-source","turns":[
            {"turn":1,"message":"Check Monday morning","started":1,"answer":"Friday","ended":2,"state":"done","steered":[
                {"text":"Check Tuesday too","at":2,"created_at":2}
            ]}
        ]}),
    );
    for (text, key, point, other, stamp) in [
        ("Check Monday morning", "1", "message", "1:steer-0", "message-time-1"),
        (
            "Check Tuesday too",
            "1:steer-0",
            "steer-0",
            "1",
            "message-time-1:steer-0",
        ),
    ] {
        let actions = ["edit", "copy", "link"].map(|action| format!("message-{action}:{key}"));
        let positions = |win: &mut VisualTestContext| actions.each_ref().map(|id| control_bounds(&view, win, id));
        let before = positions(win);
        assert!(before.iter().all(Option::is_some), "{before:?}");
        let menu = format!("message-menu:1:{point}");
        let at = control_bounds(&view, win, &menu).unwrap();
        let time = win.debug_bounds(stamp).unwrap();
        let line = view.read_with(win, |v, _| {
            v.quotes
                .last_frame
                .borrow()
                .segments
                .iter()
                .find(|s| s.display_text == text)
                .unwrap()
                .bounds
        });
        let start = gpui::point(line.left() + px(1.), line.center().y);
        win.simulate_mouse_down(start, MouseButton::Left, Default::default());
        win.simulate_mouse_move(line.center(), MouseButton::Left, Default::default());
        win.simulate_mouse_up(line.center(), MouseButton::Left, Default::default());
        win.run_until_parked();
        assert!(control_bounds(&view, win, "selection-copy").is_some());
        assert_eq!(positions(win), [None; 3]);
        assert!(control_bounds(&view, win, &format!("message-copy:{other}")).is_some());
        assert_eq!(control_bounds(&view, win, &menu), Some(at));
        assert_eq!(win.debug_bounds(stamp), Some(time));
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        assert_eq!(positions(win), before);
    }
}

#[gpui::test]
fn taking_back_a_queued_message_leaves_the_draft_ready_for_typing(cx: &mut TestAppContext) {
    for keyboard in [false, true] {
        let (view, win) = drawer(cx, 428., "source", Some(2));
        let event = |state: &str| {
            json!({"event":"queued","thread":"source","turn":3,"queued":"q-1",
                "state":state,"text":"Check the light"})
        };
        receive(&view, win, event("queued"));
        win.simulate_keystrokes("end");
        if keyboard {
            activate(win, "Take back");
        } else {
            click_drawer_control(&view, win, "unqueue:q-1");
        }
        receive(&view, win, event("removed"));
        assert!(
            win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)),
            "{keyboard}"
        );
        win.simulate_input(" here");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert_eq!(v.input.read(cx).text(), "Keep this draft here");
            assert_eq!(agent.current_draft(), "Keep this draft here");
            assert!(!agent.state().has_pending_follow_up());
            assert!(!agent.state().sending());
        });
    }
}

#[gpui::test]
fn clicking_copy_keeps_the_caret_in_the_draft_for_paste(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 420., "source", Some(2));
    win.simulate_keystrokes("end");
    let before = view.read_with(win, |v, cx| v.input.read(cx).text());
    click_drawer_control(&view, win, "reply-copy:2");
    assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_keystrokes("ctrl-v");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert_eq!(v.input.read(cx).text(), format!("{before}Tuesday"));
    });
}

#[gpui::test]
fn a_message_menu_branches_at_the_earlier_reply_and_never_at_streaming_text(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        let controls = controls_on_display(&frame, 0.);
        assert!(!controls.iter().any(|c| c.id == "message-menu:3:reply"));
        assert!(controls.iter().any(|c| c.id == "message-menu:3:message"));
    });
    click_drawer_control(&view, win, "message-menu:1:reply");
    check_action(win, "Branch from here", true);
    click_drawer_control(&view, win, "thread-menu:branch");
    check_fork(&view, win, 1, json!("reply"));
}

#[gpui::test]
fn a_right_click_on_the_persons_message_opens_its_own_branch_point(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 1000., "source", Some(2));
    let at = view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        frame
            .controls
            .iter()
            .find(|(id, _, _)| id == "message-menu:2:message")
            .unwrap()
            .1
            .center()
    });
    win.simulate_mouse_down(at, MouseButton::Right, Default::default());
    win.simulate_mouse_up(at, MouseButton::Right, Default::default());
    win.run_until_parked();
    check_action(win, "Branch from here", true);
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    check_fork(&view, win, 2, json!("message"));
}

#[gpui::test]
fn the_fork_links_to_the_saved_message_and_offers_a_separate_copy_before_sending(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "child", Some(2));
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Link && n.label() == Some("From reply 1 · Choose a day"))
    );
    click_drawer_control(&view, win, "work-folder");
    receive(&view, win, json!({"reply":"project-copies","copies":[]}));
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Dialog && n.label() == Some("Where to work"))
    );
    win.simulate_keystrokes("ctrl-k a escape");
    win.run_until_parked();
    win.update(|w, cx| {
        let v = view.read(cx);
        assert!(v.navigation().thread_menu.is_none());
        assert!(!v.model.read(cx).agent.folder_picker_open());
        assert!(v.input.focus_handle(cx).is_focused(w));
    });
    click_drawer_control(&view, win, "fork-origin:source:1");
    let long = "A longer paragraph.\n\n".repeat(40);
    receive(
        &view,
        win,
        json!({"reply":"resumed","thread":"source","turns":[
            {"turn":1,"message":long,"state":"done","answer":"Monday","ended":1},
            {"turn":2,"message":"Correction","state":"done","answer":long,"ended":2}
        ]}),
    );
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().thread(), Some("source"));
        assert!(
            controls_on_display(&v.frame.borrow(), 0.)
                .iter()
                .any(|c| c.id == "fork-child:child")
        );
    });
    click_drawer_control(&view, win, "fork-child:child");
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().thread(), Some("child"));
        assert_eq!(v.model.read(cx).agent.current_draft(), "Keep this draft");
    });
}

#[gpui::test]
fn tab_and_enter_open_a_message_menu_without_sending_the_draft(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    activate(win, "More for reply 1");
    check_action(win, "Branch from here", true);
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    check_fork(&view, win, 1, json!("reply"));
}

#[gpui::test]
fn tab_reveals_the_earlier_message_menu_and_its_fork_link(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    win.simulate_resize(size(px(360.), px(480.)));
    let long = "Later work.\n\n".repeat(32);
    receive(
        &view,
        win,
        json!({"reply":"resumed","thread":"source","turns":[
            {"turn":1,"message":"When?","state":"done","answer":"Monday","ended":1},
            {"turn":2,"message":"Correction","state":"done","answer":long,"ended":2}
        ]}),
    );
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    win.update(|w, cx| {
        view.read(cx).scroll.active.handle.scroll_to_bottom();
        w.refresh();
    });
    win.run_until_parked();
    let shown = |win: &mut VisualTestContext, name: &str| {
        view.read_with(win, |v, _| {
            controls_on_display(&v.frame.borrow(), 0.).iter().any(|c| c.id == name)
        })
    };
    assert!(!shown(win, "message-menu:1:reply"));
    tab_to(win, "More for reply 1");
    assert!(shown(win, "message-menu:1:reply"));
    tab_to(win, "Fork · Monday");
    assert!(shown(win, "fork-child:child"));
}

#[gpui::test]
fn tab_and_enter_follow_both_fork_links(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "child", Some(2));
    activate(win, "From reply 1 · Choose a day");
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().thread(), Some("source"));
    });
    receive(
        &view,
        win,
        json!({"reply":"resumed","thread":"source","turns":[
            {"turn":1,"message":"When?","state":"done","answer":"Monday","ended":1}
        ]}),
    );
    activate(win, "Fork · Monday");
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().thread(), Some("child"));
        assert_eq!(v.model.read(cx).agent.current_draft(), "Keep this draft");
    });
}

#[gpui::test]
fn the_threads_list_can_fork_a_live_row_by_mouse(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    win.simulate_keystrokes("ctrl-l");
    win.run_until_parked();
    click_drawer_control(&view, win, "project-disclosure:site");
    let at = view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        frame
            .controls
            .iter()
            .find(|(id, _, _)| id == "thread:source")
            .unwrap()
            .1
            .center()
    });
    win.simulate_mouse_down(at, MouseButton::Right, Default::default());
    win.simulate_mouse_up(at, MouseButton::Right, Default::default());
    win.run_until_parked();
    check_action(win, "Fork · Through reply 2", true);
    click_drawer_control(&view, win, "thread-menu:fork");
    receive(
        &view,
        win,
        json!({"reply":"forked","thread":"fresh","key":format!("{:032x}",12),
        "origin":{"thread":"source","point":{"turn":2,"message":"reply"}}}),
    );
    view.read_with(win, |v, cx| {
        let ctrl = &v.model.read(cx).agent;
        assert_eq!(ctrl.state().thread(), Some("fresh"));
        assert!(!ctrl.state().list_view());
        assert_eq!(ctrl.draft_for("source"), Some("Keep this draft"));
    });
}

#[gpui::test]
fn a_waiting_command_keeps_the_menu_available_and_does_not_take_the_fork_shortcut(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 430., "source", Some(2));
    receive(
        &view,
        win,
        json!({"event":"request","thread":"source","turn":3,"request":"ask","kind":"command",
        "title":"Check the time","state":"waiting","answers":[{"answer":"once","label":"Allow once"}]}),
    );
    click_drawer_control(&view, win, "thread-more");
    check_action(win, "Fork · Through reply 2", true);
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert!(!v.model.read(cx).agent.render_snapshot().header_menu);
    });
    win.simulate_keystrokes("ctrl-k f o r k enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert_eq!(
            v.model.read(cx).agent.state().turns()[2].requests[0].state,
            crate::agent::types::RequestState::Waiting
        );
    });
    check_fork(&view, win, 2, json!("reply"));
}

#[gpui::test]
fn repeated_identical_follow_ups_have_different_branch_points(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 430., "source", Some(2));
    receive(
        &view,
        win,
        json!({"reply":"resumed","thread":"source","turns":[
            {"turn":1,"message":"When?","answer":"Monday","ended":1,"state":"done","steered":[
                {"text":"Please check","at":2},{"text":"Please check","at":2}
            ]}
        ]}),
    );
    click_drawer_control(&view, win, "message-menu:1:steer-1");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    check_fork(&view, win, 1, json!({"steer":1}));
}

#[gpui::test]
fn an_attached_side_offers_neither_fork_nor_branch_from_here_until_it_is_independent(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    let mut side = rows(Some(2));
    side["threads"][0]["side"] = json!({"thread":"child","turn":1,"independent":false,"context":"handoff"});
    receive(&view, win, side.clone());
    let menus = |view: &Entity<AgentSurface>, win: &mut VisualTestContext| {
        view.read_with(win, |v, _| {
            controls_on_display(&v.frame.borrow(), 0.)
                .iter()
                .filter(|c| c.id.starts_with("message-menu:"))
                .count()
        })
    };
    assert_eq!(menus(&view, win), 0);
    win.simulate_keystrokes("ctrl-k f o r k");
    win.run_until_parked();
    check_action(win, "Fork · Make independent first", false);
    win.simulate_keystrokes("escape");
    side["threads"][0]["side"]["independent"] = json!(true);
    receive(&view, win, side);
    assert!(menus(&view, win) > 0);
    win.simulate_keystrokes("ctrl-k f o r k");
    win.run_until_parked();
    check_action(win, "Fork · Through reply 2", true);
}

#[gpui::test]
fn a_side_says_when_independence_leaves_it_less_access_before_it_is_confirmed(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    let mut side = rows(Some(2));
    side["threads"][0]["side"] = json!({"thread":"child","turn":1,"independent":false,"context":"handoff"});
    receive(&view, win, side);
    click_drawer_control(&view, win, "ask-promotion");
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    for said in [
        "keeps its current access, unless Lever can’t keep to both its mode and the parent’s",
        "In that case it asks first and only reads until you pick another mode",
    ] {
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label().is_some_and(|label| label.contains(said))),
            "{said}"
        );
    }
}

#[gpui::test]
fn an_active_root_allowance_can_be_ended_from_the_keyboard(cx: &mut TestAppContext) {
    for (width, key) in [(360., "enter"), (1100., "space")] {
        let (view, win) = drawer(cx, width, "source", Some(2));
        let model = view.read_with(win, |v, _| v.model.clone());
        model.update(win, |m, cx| {
            m.agent.handle_intent(AgentIntent::RootState {
                yolo: false,
                until: None,
                allowances: vec!["source".into()],
            });
            cx.notify();
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        let label = "End root access for this thread";
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
        );
        assert!(!tree.nodes.iter().any(|(_, node)| node.label() == Some("Act as root")));
        tab_to(win, label);
        win.simulate_keystrokes(key);
        win.run_until_parked();
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "Keep this draft");
            assert!(m.agent.state().thread_has_root_allowance());
        });
    }
}

#[gpui::test]
fn choosing_a_thread_menu_item_by_mouse_keeps_the_keyboard_in_the_drawer(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    click_drawer_control(&view, win, "thread-more");
    click_drawer_control(&view, win, "root-allowance");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_keystrokes("ctrl-k f o r k");
    win.run_until_parked();
    check_action(win, "Fork · Through reply 2", true);
}

fn header_menu_open(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> bool {
    view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot().header_menu)
}

fn focus_more(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    win.update(|w, cx| {
        let more = view.read(cx).header_keys().unwrap().more.clone();
        w.focus(&more, cx);
    });
    win.run_until_parked();
    assert_eq!(focused_label(win).as_deref(), Some("More for this thread"));
}

fn press(win: &mut VisualTestContext, keys: &str) -> Option<String> {
    win.simulate_keystrokes(keys);
    win.run_until_parked();
    focused_label(win)
}

#[gpui::test]
fn holding_more_never_takes_a_thread_action_or_reopens_the_menu(cx: &mut TestAppContext) {
    for key in ["enter", "space"] {
        for (reply, item) in [(None, "Act as root"), (Some(2), "Fork · Through reply 2")] {
            let (view, win) = drawer(cx, 360., "source", reply);
            focus_more(&view, win);
            super::press_and_hold(win, key);
            assert!(header_menu_open(&view, win), "{key} {item}");
            assert_eq!(focused_label(win).as_deref(), Some(item));
            view.read_with(win, |v, cx| {
                let agent = &v.model.read(cx).agent;
                assert!(!agent.render_snapshot().forking);
                assert_eq!(agent.current_draft(), "Keep this draft");
            });
            if reply.is_some() {
                super::press_and_hold(win, key);
                assert!(!header_menu_open(&view, win));
                assert_eq!(focused_label(win).as_deref(), Some("More for this thread"));
                check_fork(&view, win, 2, json!("reply"));
            } else {
                press(win, "escape");
                assert!(!header_menu_open(&view, win));
            }
        }
    }
}

#[gpui::test]
fn the_thread_menu_fits_a_short_display_and_keeps_the_focused_item_in_view(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    for (width, height) in [(213., 133.), (256., 160.), (340., 200.), (360., 480.)] {
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        focus_more(&view, win);
        for (key, label, target) in [
            ("enter", "Fork · Through reply 2", "fork:source:2"),
            ("down", "Act as root", "root-allowance"),
        ] {
            assert_eq!(press(win, key).as_deref(), Some(label));
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            super::projects::focus_outline(&view, win, target);
            for name in ["fork:source:2", "root-allowance", "make-project"] {
                let b = super::projects::control_bounds(&view, win, name).unwrap();
                assert!(
                    b.left() >= px(0.)
                        && b.top() >= px(0.)
                        && b.right() <= px(width)
                        && b.bottom() <= px(height)
                        && b.size.height >= px(24.),
                    "{width} × {height} {name} {b:?}"
                );
            }
        }
        assert_eq!(press(win, "escape").as_deref(), Some("More for this thread"));
    }
}

#[gpui::test]
fn the_keyboard_opens_the_header_menu_and_forks_from_it(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    focus_more(&view, win);
    assert_eq!(press(win, "enter").as_deref(), Some("Fork · Through reply 2"));
    assert!(header_menu_open(&view, win));
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.current_draft(), "Keep this draft");
    });
    assert_eq!(press(win, "enter").as_deref(), Some("More for this thread"));
    assert!(!header_menu_open(&view, win));
    check_fork(&view, win, 2, json!("reply"));
}

#[gpui::test]
fn one_tab_or_down_reaches_the_header_menu_and_the_keys_stay_in_it(cx: &mut TestAppContext) {
    for reply in [Some(2), None] {
        let items: &[&str] = if reply.is_some() {
            &["Fork · Through reply 2", "Act as root"]
        } else {
            &["Act as root"]
        };
        for (next, back) in [("tab", "shift-tab"), ("down", "up")] {
            let (view, win) = drawer(cx, 360., "source", reply);
            click_drawer_control(&view, win, "thread-more");
            assert!(header_menu_open(&view, win));
            press(win, "escape");
            assert!(!header_menu_open(&view, win));
            assert_eq!(focused_label(win).as_deref(), Some("More for this thread"));

            click_drawer_control(&view, win, "thread-more");
            for item in items.iter().chain([&items[0]]) {
                assert_eq!(press(win, next).as_deref(), Some(*item), "{next} {reply:?}");
            }
            assert_eq!(press(win, back).as_deref(), items.last().copied(), "{back} {reply:?}");
            assert!(header_menu_open(&view, win));
            assert_eq!(press(win, "escape").as_deref(), Some("More for this thread"));
            assert!(!header_menu_open(&view, win));
        }
    }
}

#[gpui::test]
fn the_keyboard_leaves_the_header_menu_for_more_or_the_composer_and_a_refused_fork_for_the_composer(
    cx: &mut TestAppContext,
) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    focus_more(&view, win);
    press(win, "enter");
    assert_eq!(press(win, "down").as_deref(), Some("Act as root"));
    assert_eq!(press(win, "enter").as_deref(), Some("More for this thread"));
    assert!(!header_menu_open(&view, win));

    assert_eq!(press(win, "enter").as_deref(), Some("Fork · Through reply 2"));
    assert_eq!(press(win, "enter").as_deref(), Some("More for this thread"));
    receive(
        &view,
        win,
        json!({"reply":"error","code":"invalid-request","request":format!("{:032x}",12),"message":"Choose a saved message."}),
    );
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().error(), Some("Choose a saved message."));
    });
    assert!(!header_menu_open(&view, win));
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));

    click_drawer_control(&view, win, "thread-more");
    assert_eq!(press(win, "tab").as_deref(), Some("Fork · Through reply 2"));
    assert_eq!(press(win, "tab").as_deref(), Some("Act as root"));
    press(win, "enter");
    assert!(!header_menu_open(&view, win));
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn the_header_menu_stays_away_when_lever_refuses_a_fork_or_answers_after_a_move(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    let menu_shown = |win: &mut VisualTestContext| {
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        tree.nodes.iter().any(|(_, n)| n.role() == Role::MenuItem)
    };
    click_drawer_control(&view, win, "thread-more");
    assert!(menu_shown(win));
    click_drawer_control(&view, win, "fork:source:2");
    receive(
        &view,
        win,
        json!({"reply":"error","code":"invalid-request","request":format!("{:032x}",12),"message":"Choose a saved message."}),
    );
    view.read_with(win, |v, cx| {
        let ctrl = &v.model.read(cx).agent;
        assert_eq!(ctrl.state().error(), Some("Choose a saved message."));
        assert!(!ctrl.render_snapshot().forking);
        assert!(!ctrl.render_snapshot().header_menu);
    });
    assert!(!menu_shown(win));
    click_drawer_control(&view, win, "thread-more");
    click_drawer_control(&view, win, "fork:source:2");
    win.simulate_keystrokes("ctrl-l");
    win.run_until_parked();
    receive(
        &view,
        win,
        json!({"reply":"forked","thread":"fresh","key":format!("{:032x}",13),
        "origin":{"thread":"source","point":{"turn":2,"message":"reply"}}}),
    );
    view.read_with(win, |v, cx| {
        assert!(!v.model.read(cx).agent.render_snapshot().header_menu);
    });
    assert!(!menu_shown(win));
}

fn check_button(win: &mut VisualTestContext, name: &str, enabled: bool) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let names = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::Button)
        .map(|(_, n)| (n.label().unwrap_or_default(), !n.is_disabled()))
        .collect::<Vec<_>>();
    assert!(names.contains(&(name, enabled)), "{names:?}");
}

#[gpui::test]
fn a_wide_split_header_offers_fork_beside_its_other_actions(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 1100., "source", None);
    view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        let controls = controls_on_display(&frame, 0.);
        assert!(!controls.iter().any(|c| c.id == "thread-more"));
        assert!(controls.iter().any(|c| c.id == "make-project"));
    });
    check_button(win, "Fork · No completed reply", false);
    receive(&view, win, rows(Some(2)));
    check_button(win, "Fork · Through reply 2", true);
    activate(win, "Fork · Through reply 2");
    check_fork(&view, win, 2, json!("reply"));
}

fn focused_label(win: &mut VisualTestContext) -> Option<String> {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .find(|(id, _)| *id == tree.focus)
        .and_then(|(_, n)| n.label().map(str::to_owned))
}

pub(super) fn arrow_to_row(win: &mut VisualTestContext, title: &str) {
    win.simulate_keystrokes("ctrl-l");
    win.run_until_parked();
    assert!(
        (0..8).any(|_| {
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let found = tree.nodes.iter().any(|(id, node)| {
                *id == tree.focus && node.role() == Role::ListItem && node.label().is_some_and(|l| l.starts_with(title))
            });
            if !found {
                win.simulate_keystrokes("down");
            }
            found
        }),
        "{title}"
    );
}

#[gpui::test]
fn escape_from_ctrl_k_returns_to_the_row_or_the_composer_it_was_opened_from(cx: &mut TestAppContext) {
    for width in [360., 1100.] {
        let (view, win) = drawer(cx, width, "source", Some(2));
        if width < 760. {
            win.simulate_keystrokes("ctrl-l");
            win.run_until_parked();
        }
        if view.read_with(win, |v, _| {
            !controls_on_display(&v.frame.borrow(), 0.)
                .iter()
                .any(|c| c.id == "thread:source")
        }) {
            click_drawer_control(&view, win, "project-disclosure:site");
        }
        arrow_to_row(win, "Choose a day");
        win.simulate_keystrokes("ctrl-k");
        win.run_until_parked();
        check_action(win, "Fork · Through reply 2", true);
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        assert!(view.read_with(win, |v, _| v.navigation().thread_menu.is_none()));
        assert!(
            focused_label(win).is_some_and(|l| l.starts_with("Choose a day")),
            "{width}: {:?}",
            focused_label(win)
        );
        if width >= 760. {
            win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
            win.simulate_keystrokes("ctrl-k escape");
            win.run_until_parked();
            win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        }
    }
}

#[gpui::test]
fn ctrl_k_replaces_the_header_and_share_menus_and_waits_out_a_confirmation_or_a_quote(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    let commands = |view: &Entity<AgentSurface>, win: &mut VisualTestContext| {
        view.read_with(win, |v, _| v.navigation().thread_menu.is_some())
    };
    click_drawer_control(&view, win, "thread-more");
    win.simulate_keystrokes("ctrl-k");
    win.run_until_parked();
    assert!(commands(&view, win));
    view.read_with(win, |v, cx| {
        assert!(!v.model.read(cx).agent.render_snapshot().header_menu);
    });
    check_action(win, "Fork · Through reply 2", true);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(!tree.nodes.iter().any(|(_, n)| n.label() == Some("Make a project")));
    win.simulate_keystrokes("escape");
    win.run_until_parked();

    click_drawer_control(&view, win, "share-clipboard");
    view.read_with(win, |v, cx| assert!(v.model.read(cx).agent.share_menu_open()));
    win.simulate_keystrokes("ctrl-k");
    win.run_until_parked();
    assert!(commands(&view, win));
    view.read_with(win, |v, cx| assert!(!v.model.read(cx).agent.share_menu_open()));
    win.simulate_keystrokes("escape");
    win.run_until_parked();

    win.update(|w, cx| view.update(cx, |v, cx| v.action(ThreadAction::AskDelete, w, cx)));
    win.run_until_parked();
    view.read_with(win, |v, cx| assert!(v.model.read(cx).agent.confirm_delete()));
    win.simulate_keystrokes("ctrl-k");
    win.run_until_parked();
    assert!(!commands(&view, win));
    view.read_with(win, |v, cx| assert!(v.model.read(cx).agent.confirm_delete()));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    view.read_with(win, |v, cx| assert!(!v.model.read(cx).agent.confirm_delete()));

    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            use crate::drawer::selection::{SelectionPoint, ThreadSelection};
            let segment = v
                .quotes
                .last_frame
                .borrow()
                .segments
                .iter()
                .find(|s| s.display_text == "Monday")
                .unwrap()
                .clone();
            let anchor = SelectionPoint {
                segment: segment.segment_ix,
                offset: 0,
            };
            v.quotes.selection = Some(ThreadSelection {
                scope: segment.scope,
                anchor,
                head: SelectionPoint { offset: 6, ..anchor },
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            });
            assert!(v.open_quote_popover_from_selection(w, cx));
        });
    });
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-k");
    win.run_until_parked();
    assert!(!commands(&view, win));
    assert!(view.read_with(win, |v, _| v.has_quote_popover()));
}

#[gpui::test]
fn ctrl_k_waits_out_the_question_before_a_side_is_made_independent(cx: &mut TestAppContext) {
    let (view, win) = super::waiting_child_window(cx);
    win.simulate_resize(size(px(480.), px(720.)));
    win.run_until_parked();
    click_drawer_control(&view, win, "ask-promotion");
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.confirm_promotion()));
    win.simulate_keystrokes("ctrl-k");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert!(v.navigation().thread_menu.is_none());
        assert!(v.model.read(cx).agent.confirm_promotion());
    });
}

#[gpui::test]
fn the_more_button_keeps_its_tip_off_the_open_header_menu(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    let more = view.read_with(win, |v, _| {
        v.frame
            .borrow()
            .controls
            .iter()
            .find(|(id, _, _)| id == "thread-more")
            .unwrap()
            .1
    });
    let tip = |win: &mut VisualTestContext| {
        win.executor().advance_clock(std::time::Duration::from_millis(800));
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        win.debug_bounds("Tip: More for this thread").is_some()
    };
    win.simulate_mouse_move(more.center(), None, Default::default());
    assert!(tip(win));
    win.simulate_mouse_move(gpui::point(px(20.), px(400.)), None, Default::default());
    assert!(!tip(win));
    win.simulate_mouse_move(more.center(), None, Default::default());
    win.simulate_click(more.center(), Default::default());
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert!(v.model.read(cx).agent.render_snapshot().header_menu);
    });
    assert!(!tip(win));
    win.simulate_mouse_move(more.center() + gpui::point(px(1.), px(0.)), None, Default::default());
    assert!(!tip(win));
    win.simulate_keystrokes("escape");
    win.simulate_mouse_move(gpui::point(px(20.), px(400.)), None, Default::default());
    assert!(!tip(win));
    tab_to(win, "More for this thread");
    win.simulate_mouse_move(more.center(), None, Default::default());
    assert!(tip(win));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert!(v.model.read(cx).agent.render_snapshot().header_menu);
    });
    assert!(!tip(win));
}

#[gpui::test]
fn ctrl_k_starts_on_the_first_command_it_can_take(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", None);
    let row = |win: &mut VisualTestContext| {
        view.read_with(win, |v, _| v.navigation().thread_menu.as_ref().and_then(|m| m.row))
    };
    win.simulate_keystrokes("ctrl-k");
    win.run_until_parked();
    check_action(win, "Fork · No completed reply", false);
    assert_eq!(row(win), Some(1));
    win.simulate_keystrokes("o");
    win.run_until_parked();
    check_action(win, "Copy thread", true);
    assert_eq!(row(win), Some(1));
    win.simulate_keystrokes("backspace f");
    win.run_until_parked();
    check_action(win, "Copy folder path", true);
    assert_eq!(row(win), Some(1));
    win.simulate_keystrokes("o r k");
    win.run_until_parked();
    assert_eq!(row(win), None);
}

#[gpui::test]
fn ctrl_k_leaves_letters_typed_with_ctrl_or_alt_out_of_its_query(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    win.simulate_keystrokes("ctrl-k ctrl-a alt-a ctrl-k");
    win.run_until_parked();
    assert!(view.read_with(win, |v, _| v.navigation().thread_menu.is_some()));
    check_action(win, "Fork · Through reply 2", true);
    win.simulate_keystrokes("a");
    win.run_until_parked();
    check_action(win, "New thread", true);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        !tree
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Fork · Through reply 2"))
    );
}

#[gpui::test]
fn a_dimmed_fork_says_what_to_do_first(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    let mut side = rows(Some(2));
    side["threads"][0]["side"] = json!({"thread":"child","turn":1,"independent":false,"context":"handoff"});
    receive(&view, win, side);
    win.simulate_keystrokes("ctrl-k f o r k");
    win.run_until_parked();
    check_action(win, "Fork · Make independent first", false);
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    let mut undecided = rows(Some(2));
    undecided["threads"][0]["project"] = json!(null);
    undecided["threads"][0]["project_choices"] = json!(["site", "other"]);
    receive(&view, win, undecided.clone());
    win.simulate_keystrokes("ctrl-k f o r k");
    win.run_until_parked();
    check_action(win, "Fork · Choose project first", false);
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    let mut task = rows(Some(2));
    task["threads"][0]["parent"] =
        json!({"access":"files-only","thread":"boss","turn":1,"group":"check","task":"test"});
    receive(&view, win, task);
    win.simulate_keystrokes("ctrl-k f o r k");
    win.run_until_parked();
    check_action(win, "Fork · Not for a child thread", false);
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    receive(&view, win, undecided);
    click_drawer_control(&view, win, "thread-more");
    check_action(win, "Fork · Choose project first", false);
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    let mut archived = rows(Some(2));
    archived["threads"][0]["archived"] = json!(true);
    receive(&view, win, archived);
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().thread(), None);
    });
}

fn right_click_drawer_control(view: &Entity<AgentSurface>, win: &mut VisualTestContext, control: &str) {
    let at = view.read_with(win, |v, _| {
        v.frame
            .borrow()
            .controls
            .iter()
            .find(|(id, _, _)| id == control)
            .unwrap_or_else(|| panic!("Missing {control}"))
            .1
            .center()
    });
    win.simulate_mouse_down(at, MouseButton::Right, Default::default());
    win.simulate_mouse_up(at, MouseButton::Right, Default::default());
    win.run_until_parked();
}

#[gpui::test]
fn a_row_or_message_menu_replaces_the_share_menu(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 1100., "source", Some(2));
    click_drawer_control(&view, win, "project-disclosure:site");
    type Open = fn(&Entity<AgentSurface>, &mut VisualTestContext);
    let openers: [(&str, Open); 5] = [
        ("thread right-click", |view, win| {
            right_click_drawer_control(view, win, "thread:child");
        }),
        ("project button", |view, win| {
            click_drawer_control(view, win, "project-options:site");
        }),
        ("project right-click", |view, win| {
            right_click_drawer_control(view, win, "project-heading:site");
        }),
        ("project Shift+F10", |_, win| {
            win.simulate_keystrokes("ctrl-l shift-f10");
            win.run_until_parked();
        }),
        ("message menu", |view, win| {
            click_drawer_control(view, win, "message-menu:1:reply");
        }),
    ];
    for (name, open) in openers {
        click_drawer_control(&view, win, "share-clipboard");
        view.read_with(win, |v, cx| assert!(v.model.read(cx).agent.share_menu_open(), "{name}"));
        open(&view, win);
        view.read_with(win, |v, cx| {
            assert!(v.navigation().thread_menu.is_some(), "{name}");
            assert!(!v.model.read(cx).agent.share_menu_open(), "{name}");
        });
        win.simulate_keystrokes("escape");
        win.run_until_parked();
    }
}

#[gpui::test]
fn a_row_or_message_menu_replaces_the_header_menu(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    for message in [false, true] {
        click_drawer_control(&view, win, "thread-more");
        view.read_with(win, |v, cx| {
            assert!(v.model.read(cx).agent.render_snapshot().header_menu);
        });
        win.update(|w, cx| {
            view.update(cx, |v, cx| {
                let at = gpui::point(px(40.), px(200.));
                if message {
                    let point = crowbar_protocol::lever::ForkPoint {
                        turn: 1,
                        message: crowbar_protocol::lever::ForkMessage::Reply,
                    };
                    v.open_message_menu("source".into(), point, at, w, cx);
                } else {
                    v.open_thread_menu("source".into(), at, w, cx);
                }
            });
        });
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            assert!(v.navigation().thread_menu.is_some(), "{message}");
            assert!(!v.model.read(cx).agent.render_snapshot().header_menu, "{message}");
        });
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            !tree.nodes.iter().any(|(_, n)| n.label() == Some("Make a project")),
            "{message}"
        );
        win.simulate_keystrokes("escape");
        win.run_until_parked();
    }
}

#[gpui::test]
fn a_header_menu_closes_when_the_drawer_widens_to_show_its_actions(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    focus_more(&view, win);
    assert_eq!(press(win, "enter").as_deref(), Some("Fork · Through reply 2"));
    win.simulate_resize(size(px(1100.), px(860.)));
    win.run_until_parked();
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    assert!(!header_menu_open(&view, win));
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let roots = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.label() == Some("Act as root"))
        .map(|(_, n)| n.role())
        .collect::<Vec<_>>();
    assert_eq!(roots, [Role::Button]);
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn widening_past_more_moves_the_keyboard_from_it_to_the_composer(cx: &mut TestAppContext) {
    for escape in [false, true] {
        let (view, win) = drawer(cx, 360., "source", Some(2));
        click_drawer_control(&view, win, "thread-more");
        assert!(header_menu_open(&view, win));
        if escape {
            press(win, "escape");
            assert!(!header_menu_open(&view, win));
        }
        assert_eq!(focused_label(win).as_deref(), Some("More for this thread"), "{escape}");
        win.simulate_resize(size(px(1100.), px(860.)));
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        assert!(!header_menu_open(&view, win), "{escape}");
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            !tree
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some("More for this thread")),
            "{escape}"
        );
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w), "{escape}"));
    }
}

fn waiting_rows() -> Value {
    let mut rows = rows(Some(2));
    for owner in ["first", "second"] {
        rows["threads"]
            .as_array_mut()
            .unwrap()
            .push(json!({"thread":owner,"title":owner,"waiting":true,"working":true,
            "pending":[{"link":{"thread":owner,"turn":1,"request":"same"},"title":format!("Continue {owner}?")}]}));
    }
    rows
}

fn on_choice(label: Option<&str>, owner: &str) -> bool {
    label.is_some_and(|l| l.contains(&format!("Continue {owner}?")))
}

#[gpui::test]
fn the_request_chooser_puts_the_header_and_share_menus_away_and_keeps_tab(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "child", Some(2));
    receive(&view, win, waiting_rows());
    for opener in ["thread-more", "share-clipboard"] {
        click_drawer_control(&view, win, opener);
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert!(
                agent.render_snapshot().header_menu || agent.share_menu_open(),
                "{opener}"
            );
        });
        let label = press(win, "ctrl-shift-l");
        assert!(on_choice(label.as_deref(), "first"), "{opener} {label:?}");
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert!(!agent.render_snapshot().header_menu, "{opener}");
            assert!(!agent.share_menu_open(), "{opener}");
        });
        let label = press(win, "escape");
        assert!(!on_choice(label.as_deref(), "first"), "{opener} {label:?}");
    }

    win.simulate_keystrokes("ctrl-shift-l");
    win.run_until_parked();
    win.update(|w, cx| view.update(cx, |v, cx| v.action(ThreadAction::HeaderMenu, w, cx)));
    win.run_until_parked();
    assert!(header_menu_open(&view, win));
    let label = press(win, "tab");
    assert!(on_choice(label.as_deref(), "second"), "{label:?}");
}

#[gpui::test]
fn the_control_socket_tells_which_controls_a_menu_keeps_presses_from(cx: &mut TestAppContext) {
    for width in [360., 760., 1200.] {
        let (view, win) = drawer(cx, width, "child", Some(2));
        let listed = |win: &mut VisualTestContext| {
            view.read_with(win, |v, cx| {
                let shown = v.model.read(cx).agent_view.lock().unwrap().clone();
                let ids: Vec<_> = shown.controls.into_iter().map(|control| control.id).collect();
                (ids, shown.behind)
            })
        };
        let (own, behind) = listed(win);
        assert!(own.iter().any(|id| id == "send"));
        assert_eq!(behind, None, "{width}");
        click_drawer_control(&view, win, "share-clipboard");
        assert_eq!(listed(win).1, None, "{width}");
        press(win, "escape");
        win.simulate_keystrokes("ctrl-k");
        win.run_until_parked();
        for (opener, item) in [
            (None, "thread-menu:"),
            (Some("thread-more"), "make-project"),
            (Some("show-activity"), "activity-close"),
        ] {
            if let Some(opener) = opener {
                if !own.iter().any(|id| id == opener) {
                    continue;
                }
                click_drawer_control(&view, win, opener);
            }
            let (ids, behind) = listed(win);
            let (under, over) = ids.split_at(behind.unwrap_or_else(|| panic!("{width} {opener:?}")));
            assert!(own.iter().all(|id| under.contains(id)), "{width} {opener:?} {under:?}");
            assert!(
                over.iter().any(|id| id.starts_with(item)),
                "{width} {opener:?} {over:?}"
            );
            press(win, "escape");
            assert_eq!(listed(win), (own.clone(), None), "{width} {opener:?}");
        }
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        press(win, "shift-f10");
        assert_eq!(listed(win), (own.clone(), Some(own.len())), "{width}");
        press(win, "escape");
        assert_eq!(listed(win), (own, None), "{width}");
    }
}

#[gpui::test]
fn tab_stays_with_the_commands_over_a_header_menu(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "child", Some(2));
    win.simulate_keystrokes("ctrl-k");
    win.run_until_parked();
    win.update(|w, cx| view.update(cx, |v, cx| v.action(ThreadAction::HeaderMenu, w, cx)));
    win.run_until_parked();
    assert!(header_menu_open(&view, win));
    let label = press(win, "tab");
    assert!(view.read_with(win, |v, _| v.navigation().thread_menu.is_some()));
    assert_ne!(label.as_deref(), Some("Fork · Through reply 1"));
    assert_ne!(label.as_deref(), Some("Act as root"));
}

#[gpui::test]
fn ctrl_l_to_the_list_beside_puts_the_header_menu_away(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 760., "child", Some(2));
    click_drawer_control(&view, win, "thread-more");
    assert!(header_menu_open(&view, win));
    win.simulate_keystrokes("ctrl-l");
    win.run_until_parked();
    assert!(!header_menu_open(&view, win));
    assert!(view.read_with(win, |v, _| v.navigation().thread_menu.is_none()));
}

#[gpui::test]
fn the_header_menu_puts_the_share_menu_and_the_picker_away(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "child", Some(2));
    click_drawer_control(&view, win, "share-clipboard");
    view.read_with(win, |v, cx| assert!(v.model.read(cx).agent.share_menu_open()));
    win.update(|w, cx| view.update(cx, |v, cx| v.action(ThreadAction::HeaderMenu, w, cx)));
    win.run_until_parked();
    assert!(header_menu_open(&view, win));
    view.read_with(win, |v, cx| assert!(!v.model.read(cx).agent.share_menu_open()));
    press(win, "escape");
    assert!(!header_menu_open(&view, win));

    click_drawer_control(&view, win, "picker");
    assert!(view.read_with(win, |v, _| v.picker_open));
    focus_more(&view, win);
    press(win, "enter");
    assert!(header_menu_open(&view, win));
    assert!(!view.read_with(win, |v, _| v.picker_open));
}

#[gpui::test]
fn a_digit_or_page_key_stays_with_an_open_header_menu(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "child", Some(2));
    receive(
        &view,
        win,
        json!({"reply":"resumed","thread":"child","working":true,"cwd":"/work/site",
            "turns":[{"turn":1,"state":"working","message":"When?","answer":"Monday",
                "requests":[{"request":"question","kind":"question","state":"waiting","title":"Scope",
                    "questions":[{"id":"which","prompt":"Which day?","options":[{"id":"first","label":"Monday"}]}]}]}]}),
    );
    click_drawer_control(&view, win, "answer-question");
    let chosen = |view: &Entity<AgentSurface>, win: &mut VisualTestContext| {
        view.read_with(win, |v, cx| {
            let question = v.model.read(cx).agent.pending_question().unwrap();
            v.question_advance_task.is_some() || question.is_complete
        })
    };
    click_drawer_control(&view, win, "thread-more");
    assert!(header_menu_open(&view, win));
    press(win, "1");
    press(win, "alt-1");
    press(win, "pagedown");
    assert!(header_menu_open(&view, win));
    assert!(!chosen(&view, win));
    press(win, "escape");
    assert!(!header_menu_open(&view, win));
    press(win, "1");
    assert!(chosen(&view, win));
}

#[gpui::test]
fn permission_shortcuts_wait_for_the_header_and_edit_menus_to_close(cx: &mut TestAppContext) {
    for header in [false, true] {
        let (view, win) = drawer(cx, 360., "child", Some(2));
        receive(
            &view,
            win,
            json!({"reply":"resumed","thread":"child","working":true,"cwd":"/work/site",
                "turns":[{"turn":1,"state":"working","message":"Check the build",
                    "requests":[{"request":"ask","kind":"command","state":"waiting","detail":"printf HARBOR",
                        "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}]}]}),
        );
        let sent = |win: &mut VisualTestContext| {
            view.read_with(win, |v, cx| {
                v.model.read(cx).agent.state().turns()[0].requests[0].sending.clone()
            })
        };
        if header {
            click_drawer_control(&view, win, "thread-more");
            assert!(header_menu_open(&view, win));
        } else {
            win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
            press(win, "shift-f10");
            assert!(view.read_with(win, |v, cx| v.input.read(cx).has_context_menu()));
        }
        win.update(gpui::Window::simulate_next_frame);
        press(win, "alt-1");
        assert_eq!(sent(win), None, "header menu {header}");
        press(win, "escape");
        assert!(!header_menu_open(&view, win));
        assert!(!view.read_with(win, |v, cx| v.input.read(cx).has_context_menu()));
        win.update(gpui::Window::simulate_next_frame);
        press(win, "alt-2");
        assert_eq!(sent(win).as_deref(), Some("no"));
    }
}

#[gpui::test]
fn typing_in_the_split_list_cannot_select_an_answer_in_the_thread(cx: &mut TestAppContext) {
    for rename in [false, true] {
        let (view, win) = drawer(cx, 1024., "child", Some(2));
        receive(
            &view,
            win,
            json!({"reply":"resumed","thread":"child","working":true,"cwd":"/work/site",
                "turns":[{"turn":1,"state":"working","message":"When?",
                    "requests":[{"request":"question","kind":"question","state":"waiting","title":"Scope",
                        "questions":[{"id":"which","prompt":"Which day?","options":[{"id":"first","label":"Monday"}]}]}]}]}),
        );
        click_drawer_control(&view, win, "answer-question");
        if rename {
            press(win, "ctrl-l f2");
            assert!(view.read_with(win, |v, _| v.renaming.is_some()));
        } else {
            click_drawer_control(&view, win, "filter");
            win.update(|w, cx| assert!(view.read(cx).filter_input.focus_handle(cx).is_focused(w)));
        }
        for stroke in ["1", "alt-1"] {
            press(win, stroke);
            view.read_with(win, |v, cx| {
                let question = v.model.read(cx).agent.pending_question().unwrap();
                assert!(
                    v.question_advance_task.is_none() && !question.is_complete,
                    "{rename} {stroke}"
                );
                let field = if rename { &v.rename_input } else { &v.filter_input };
                assert!(field.read(cx).text().contains('1'), "{rename} {stroke}");
            });
        }
    }
}

#[gpui::test]
fn the_more_button_says_whether_its_menu_is_open(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    let expanded = |win: &mut VisualTestContext| {
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        tree.nodes
            .iter()
            .find(|(_, n)| n.label() == Some("More for this thread"))
            .and_then(|(_, n)| n.is_expanded())
    };
    assert_eq!(expanded(win), Some(false));
    click_drawer_control(&view, win, "thread-more");
    assert_eq!(expanded(win), Some(true));
    press(win, "escape");
    assert_eq!(expanded(win), Some(false));
}

#[gpui::test]
fn a_command_that_stays_in_the_list_returns_to_the_row_ctrl_k_came_from(cx: &mut TestAppContext) {
    for (query, command) in [
        ("thread id", "Copy thread ID"),
        ("folder path", "Copy folder path"),
        ("copy thread", "Copy thread"),
    ] {
        let (view, win) = drawer(cx, 360., "source", Some(2));
        win.simulate_keystrokes("ctrl-l");
        win.run_until_parked();
        if view.read_with(win, |v, _| {
            !controls_on_display(&v.frame.borrow(), 0.)
                .iter()
                .any(|c| c.id == "thread:source")
        }) {
            click_drawer_control(&view, win, "project-disclosure:site");
        }
        arrow_to_row(win, "Choose a day");
        win.simulate_keystrokes("ctrl-k");
        win.simulate_input(query);
        win.run_until_parked();
        check_action(win, command, true);
        press(win, "enter");
        assert!(
            view.read_with(win, |v, _| v.navigation().thread_menu.is_none()),
            "{query}"
        );
        assert!(
            focused_label(win).is_some_and(|l| l.starts_with("Choose a day")),
            "{query}: {:?}",
            focused_label(win)
        );
    }
}

#[gpui::test]
fn ctrl_k_ignores_every_key_held_with_ctrl_alt_or_super(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "source", Some(2));
    for key in [
        "ctrl-backspace",
        "ctrl-space",
        "alt-space",
        "super-space",
        "ctrl-enter",
        "alt-enter",
    ] {
        win.simulate_keystrokes("ctrl-k a");
        win.run_until_parked();
        win.simulate_keystrokes(key);
        win.run_until_parked();
        assert!(
            view.read_with(win, |v, _| v.navigation().thread_menu.is_some()),
            "{key}"
        );
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let items = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::MenuItem)
            .filter_map(|(_, n)| n.label())
            .collect::<Vec<_>>();
        assert!(items.contains(&"New thread"), "{key}: {items:?}");
        assert!(!items.iter().any(|item| item.starts_with("Fork")), "{key}: {items:?}");
        win.simulate_keystrokes("escape");
        win.run_until_parked();
    }
}

#[gpui::test]
fn a_click_on_the_model_chip_over_the_header_menu_only_closes_the_menu(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, 360., "child", Some(2));
    click_drawer_control(&view, win, "thread-more");
    assert!(header_menu_open(&view, win));
    click_drawer_control(&view, win, "picker");
    assert!(!header_menu_open(&view, win));
    assert!(!view.read_with(win, |v, _| v.picker_open));
    click_drawer_control(&view, win, "picker");
    assert!(view.read_with(win, |v, _| v.picker_open));
    assert!(!header_menu_open(&view, win));
}

#[gpui::test]
fn person_message_footer_shows_time_and_runs_copy_link_and_edit_in_fork(cx: &mut TestAppContext) {
    use chrono::TimeZone;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let same_day_ts = chrono::Local
        .timestamp_opt(now, 0)
        .single()
        .unwrap()
        .date_naive()
        .and_hms_opt(16, 18, 0)
        .and_then(|dt| chrono::Local.from_local_datetime(&dt).single())
        .unwrap()
        .timestamp();

    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = drawer_test_model(cx);
    model.update(cx, |m, _| {
        let mut ctrl = AgentController::restore(Default::default(), 12);
        ctrl.handle_event(AgentEvent::Connected {
            status: StatusInfo {
                lever_version: "test".into(),
                harness_started: true,
                harnesses: vec!["Codex".into()],
                harness_ids: vec!["work".into()],
                sign_in: Default::default(),
                free_hosted_models: false,
                models_chosen: true,
                default_mode: None,
                new_thread: Default::default(),
                last_pick: Default::default(),
                settings_error: None,
            },
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        });
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        ctrl.handle_event(
            parse_agent_event(&json!({"event":"threads","threads":[
                {"thread":"t-source","title":"Color picker","cwd":"/work/site","project":"site","turns":2,"last_reply":2}
            ]}))
            .unwrap(),
        );
        ctrl.handle_event(
            parse_agent_event(
                &json!({"reply":"projects","projects":[{"id":"site","name":"Site","primary":"/work/site"}]}),
            )
            .unwrap(),
        );
        ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-source".into())));
        ctrl.handle_event(
            parse_agent_event(&json!({
                "reply": "resumed",
                "thread": "t-source",
                "cwd": "/work/site",
                "turns": [
                    {
                        "turn": 1,
                        "message": "First prompt",
                        "answer": "First answer",
                        "state": "done",
                        "started": same_day_ts,
                        "ended": same_day_ts + 5,
                        "steered": [
                            {"text": "Add wheel", "at": 5, "created_at": same_day_ts + 60}
                        ]
                    },
                    {
                        "turn": 2,
                        "message": "Second prompt",
                        "answer": "Second answer",
                        "state": "done",
                        "started": same_day_ts + 120,
                        "ended": same_day_ts + 125
                    }
                ]
            }))
            .unwrap(),
        );
        m.agent = ctrl;
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 960., false, cx));
    win.simulate_resize(size(px(960.), px(860.)));
    win.run_until_parked();

    let expected_time =
        crate::drawer::render::turn::format_message_time(same_day_ts, now, TimeFormat::TwelveHour).unwrap();
    assert_eq!(expected_time, "4:18 PM");
    let earlier_day = same_day_ts - 86_400 * 2;
    let earlier_day_text =
        crate::drawer::render::turn::format_message_time(earlier_day, now, TimeFormat::TwentyFourHour).unwrap();
    assert!(
        earlier_day_text.ends_with("16:18") && earlier_day_text.contains(','),
        "{earlier_day_text}"
    );
    let earlier_year = same_day_ts - 86_400 * 400;
    let earlier_year_text =
        crate::drawer::render::turn::format_message_time(earlier_year, now, TimeFormat::TwelveHour).unwrap();
    assert!(earlier_year_text.matches(',').count() == 2, "{earlier_year_text}");

    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Draft ");
    click_drawer_control(&view, win, "message-copy:2");
    assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_keystrokes("ctrl-v");
    assert_eq!(
        view.read_with(win, |v, cx| v.input.read(cx).text()),
        "Draft Second prompt"
    );
    win.simulate_keystrokes("ctrl-a backspace");
    assert_eq!(
        win.read(|cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some("Second prompt".to_string())
    );
    assert!(view.read_with(win, |v, _| v.is_copied("message-copy:t-source:2")));

    click_drawer_control(&view, win, "message-link:2");
    assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
    assert_eq!(
        win.read(|cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some("crowbar-thread://t-source#turn-2".to_string())
    );
    assert!(view.read_with(win, |v, _| v.is_copied("message-link:t-source:2")));

    click_drawer_control(&view, win, "message-menu:2:reply");
    check_action(win, "Copy link", true);
    click_drawer_control(&view, win, "thread-menu:copy-message-link");
    assert_eq!(
        win.read_from_clipboard().and_then(|item| item.text()).as_deref(),
        Some("crowbar-thread://t-source#turn-2-reply")
    );

    click_drawer_control(&view, win, "message-link:1:steer-0");
    assert_eq!(
        win.read(|cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some("crowbar-thread://t-source#turn-1-steer-1".to_string())
    );

    click_drawer_control(&view, win, "message-menu:2:message");
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let menu_labels: Vec<&str> = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::MenuItem)
        .filter_map(|(_, n)| n.label())
        .collect();
    assert_eq!(
        menu_labels,
        vec![
            "Branch from here",
            "Edit in fork",
            "Copy message",
            "Copy link",
            "Keep as note…"
        ]
    );
    win.simulate_keystrokes("escape");
    win.run_until_parked();

    click_drawer_control(&view, win, "message-edit:1");
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.state().thread(), None);
        assert_eq!(agent.state().draft_project().map(|p| p.id.as_str()), Some("site"));
        assert_eq!(agent.current_draft(), "First prompt");
    });
}
