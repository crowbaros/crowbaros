// SPDX-License-Identifier: MIT

use super::*;

fn inventory(visible: bool) -> Value {
    let mut event = json!({"event":"projects","projects":[
        {"id":"notes","name":"Notes","primary":"/work/Notes"},
        {"id":"book","name":"Book","primary":"/work/Book"}]});
    if visible {
        event["projects"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"music","name":"Music","primary":"/work/Music"}));
    }
    event
}

fn question() -> Value {
    json!({"thread":"editor","title":"Edit","project":"book","working":true,"waiting":true,"turns":1,
        "pending":[{"link":{"thread":"editor","turn":1,"request":"card"},"title":"Protected title"}],
        "decisions":[{"link":{"thread":"editor","turn":1,"target":{"kind":"request","id":"card"}},
            "origin":"thread","reason":"private-input","project":"book","project_name":"Book"}]})
}

pub(super) fn holder() -> Value {
    json!({"thread":"reader","title":"Private thread title","state":"done","turns":1,"result_on_hold":true,
        "parent":{"thread":"planner","turn":2,"group":"review","task":"scan","access":"files-only"},
        "decisions":[{"link":{"thread":"reader","turn":1,"target":{"kind":"recovery","group":"check","revision":4}},
            "project":"music","project_name":"Music","reason":"interrupted","origin":"delegate",
            "goal":{"thread":"planner","goal":"goal-one","revision":2,"text":"Check titles"}}]})
}

pub(super) fn visit() -> Value {
    let task = json!({"access":"files-only","mode":"read-only+never","id":"part","group":"check","turn":1,
        "position":0,"state":"interrupted","started":1,"ended":2,"instance":"work","model":"example",
        "purpose":"Check the list","child":{"thread":"part","turn":1},"recovery":{"revision":4,"state":"unsent"}});
    json!({"reply":"decision-source","link":holder()["decisions"][0]["link"],
        "source":{"thread":"reader","title":"Review","instance":"work","parent":holder()["parent"],
            "turns":[{"turn":1,"message":"Check the titles","state":"done","tasks":[task]}]}})
}

fn focused(win: &mut VisualTestContext) -> String {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .find(|(id, _)| *id == tree.focus)
        .and_then(|(_, node)| node.label())
        .unwrap_or_default()
        .to_owned()
}

#[gpui::test]
fn choose_the_exact_decision_across_projects_then_return_to_the_unrelated_draft(cx: &mut TestAppContext) {
    bind(cx);
    for (width, theme) in [(360., nullkeel_light()), (760., nullkeel_dark())] {
        let model = new_thread_before_inventory(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| {
            let mut catalog = crate::theme_catalog::showing(&theme);
            catalog.active.text_size = super::super::text_size(20);
            m.themes = Some(catalog);
            m.agent.handle_event(parse_agent_event(&inventory(true)).unwrap());
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::NewInProject("notes".into())));
            m.agent_tx = Some(tx);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(920.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep this paragraph");
        let before = model.read_with(win, |m, _| m.agent.render_snapshot().active_unsent.clone());
        deliver(&view, win, json!({"event":"threads","threads":[holder(),question()]}));
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        win.simulate_keystrokes("ctrl-shift-l");
        assert!(has(win, Role::Status, "Waiting for you · 2"));
        let first = focused(win);
        for label in [
            "Waiting for an answer",
            "Private input",
            "Book",
            "Thread editor",
            "outside the conversation",
        ] {
            assert!(first.contains(label), "{first}");
        }
        assert!(!first.contains("Protected title"));
        win.simulate_keystrokes("down");
        let second = focused(win);
        for label in [
            "Recovery needed",
            "Music",
            "Goal · Check titles",
            "Delegate reader",
            "Turn 1",
            "check",
            "charge",
        ] {
            assert!(second.contains(label), "{second}");
        }
        let bounds = control_bounds(&view, win, "waiting:reader:1:recovery:check:4").unwrap();
        assert!(bounds.left() >= px(0.) && bounds.right() <= px(width));
        deliver(&view, win, inventory(false));
        let hidden = focused(win);
        assert!(
            hidden.contains("Project unavailable") && !hidden.contains("Music") && !hidden.contains("Check titles"),
            "{hidden}"
        );
        win.simulate_keystrokes("escape");
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        deliver(&view, win, inventory(true));
        win.update(|_, cx| {
            view.read(cx)
                .input
                .clone()
                .update(cx, |input, cx| input.restore_selection((9, 5), cx));
        });
        win.simulate_keystrokes("ctrl-shift-l down enter");
        let opened = commands
            .try_iter()
            .filter_map(|cmd| match cmd {
                AgentCommand::OpenDecision(link) => Some(json!(link)),
                AgentCommand::RecoverTasks(_) | AgentCommand::Answer { .. } | AgentCommand::OpenRequest(_) => {
                    panic!("wrong decision")
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(opened, [visit()["link"].clone()]);
        deliver(&view, win, visit());
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        assert!(!has(win, Role::Dialog, "Waiting for you"));
        let reached = focused(win);
        assert!(
            reached.contains("Recovery needed") && reached.contains("Check titles"),
            "{reached}"
        );
        assert!(has(win, Role::Button, "Resume · Check the list"));
        win.simulate_keystrokes("tab");
        assert_ne!(focused(win), reached);
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        win.simulate_input("that");
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "Keep that paragraph");
            assert_eq!(m.agent.state().draft_project().unwrap().id, "notes");
            assert_eq!(m.agent.render_snapshot().active_unsent, before);
            assert!(!m.agent.render_snapshot().back_from_visit);
        });
        assert!(
            !commands
                .try_iter()
                .any(|cmd| matches!(cmd, AgentCommand::RecoverTasks(_) | AgentCommand::Answer { .. }))
        );
    }
}

#[gpui::test]
fn a_decision_withdrawn_by_another_client_keeps_its_place_but_cannot_open(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(720.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("My draft");
    deliver(&view, win, inventory(true));
    deliver(&view, win, json!({"event":"threads","threads":[question(),holder()]}));
    win.simulate_keystrokes("ctrl-shift-l down enter");
    assert!(model.read_with(win, |m, _| m.agent.opening_request()));
    deliver(
        &view,
        win,
        json!({"event":"thread-changes","threads":[{"thread":"reader","state":"done","turns":1}],"removed":[]}),
    );
    deliver(&view, win, visit());
    assert!(focused(win).starts_with("No longer waiting"));
    assert!(has(win, Role::Status, "Waiting for you · 1"));
    win.simulate_keystrokes("enter");
    assert!(!model.read_with(win, |m, _| m.agent.opening_request()));
    win.simulate_keystrokes("up");
    assert!(focused(win).contains("Thread editor"));
    win.simulate_keystrokes("escape");
    win.simulate_input(" here");
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "My draft here"
    );
}

#[gpui::test]
fn a_direct_visit_keeps_the_consequence_visible_below_a_long_goal(cx: &mut TestAppContext) {
    bind(cx);
    for height in [920., 600.] {
        let model = new_thread_before_inventory(cx);
        model.update(cx, |m, _| {
            let mut catalog = crate::theme_catalog::showing(&nullkeel_light());
            catalog.active.text_size = super::super::text_size(20);
            m.themes = Some(catalog);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(height)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep my draft");
        deliver(&view, win, projects());
        let mut threads = waiting_threads(true, false);
        threads["threads"][1]["decisions"] = json!([{
            "link":{"thread":"child","turn":1,"target":{"kind":"request","id":"same"}},
            "origin":"delegate","reason":"question","project":"one","project_name":"Books",
            "goal":{"thread":"parent","goal":"goal-one","revision":2,"text":"Check every reference before revising the final chapter"}
        }]);
        deliver(&view, win, threads);
        win.simulate_keystrokes("ctrl-shift-l");
        deliver(&view, win, request_source("child"));
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let context = tree
            .nodes
            .iter()
            .map(|(_, node)| node)
            .find(|node| {
                node.role() == Role::Label
                    && node.label().is_some_and(|label| {
                        label.contains("final chapter")
                            && label.contains("Delegate child")
                            && label.contains("Your answer goes to this thread.")
                    })
            })
            .expect("project, goal, source and consequence on the visited question");
        let bounds = context.bounds().unwrap();
        let scale = f64::from(win.update(|w, _| w.scale_factor()));
        assert!(
            bounds.width() <= 360. * scale && bounds.height() >= 3. * 27. * scale,
            "{bounds:?}"
        );
        assert!(bounds.height() <= 5. * 28. * scale, "{bounds:?}");
        assert_eq!(
            model.read_with(win, |m, _| m.agent.pending_question().unwrap().thread.clone()),
            "child"
        );
        win.simulate_keystrokes("alt-left");
        win.simulate_input(" here");
        assert_eq!(
            model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
            "Keep my draft here"
        );
    }
}

#[gpui::test]
fn a_command_behind_the_list_keeps_its_destination_and_input_after_a_decision(cx: &mut TestAppContext) {
    bind(cx);
    for visit_decision in [true, false] {
        let model = new_thread_before_inventory(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| {
            m.agent.handle_event(parse_agent_event(&inventory(true)).unwrap());
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::NewInProject("notes".into())));
            m.agent_tx = Some(tx);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        let text = "/review Check the migration plan";
        win.simulate_input(text);
        win.simulate_keystrokes("end shift-left shift-left shift-left shift-left");
        let key = model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), text);
            assert!(m.agent.unsent_drafts().iter().all(|draft| draft.text != text));
            m.agent.current_draft_key()
        });
        deliver(&view, win, json!({"event":"threads","threads":[holder()]}));
        win.simulate_keystrokes("ctrl-l");
        assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
        let mut renamed = inventory(true);
        renamed["projects"][0]["name"] = json!("New name");
        deliver(&view, win, renamed);
        if visit_decision {
            win.simulate_keystrokes("ctrl-shift-l");
            deliver(&view, win, visit());
            assert!(has(win, Role::Button, "Resume · Check the list"));
        }
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        win.update(|w, cx| {
            let agent = &model.read(cx).agent;
            assert_eq!(agent.current_draft(), text);
            assert_eq!(agent.current_draft_key(), key);
            assert_eq!(agent.state().draft_project().unwrap().name, "New name");
            assert!(view.read(cx).input.focus_handle(cx).is_focused(w));
        });
        win.simulate_input("outline");
        assert_eq!(
            model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
            "/review Check the migration outline"
        );
        assert!(
            !commands
                .try_iter()
                .any(|cmd| matches!(cmd, AgentCommand::Send { .. } | AgentCommand::RecoverTasks(_)))
        );
    }
}

const UNCONFIRMED_HELPER: &str =
    "Lever cannot confirm who sent this helper. Decline the request or wait for the harness to identify the sender.";

fn refuse_answer(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    deliver_event(
        view,
        win,
        AgentEvent::Error {
            code: "working".into(),
            request: None,
            message: UNCONFIRMED_HELPER.into(),
        },
    );
}

fn refused_details(win: &mut VisualTestContext, width: f32, height: f32) -> f64 {
    refusal_bounds(win, width, height, UNCONFIRMED_HELPER)
}

fn refusal_bounds(win: &mut VisualTestContext, width: f32, height: f32, message: &str) -> f64 {
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    let bounds = |role, label| {
        tree.nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == role && n.label() == Some(label))
            .unwrap_or_else(|| panic!("missing {label} at {width} × {height}"))
            .bounds()
            .unwrap_or_else(|| panic!("hidden {label} at {width} × {height}"))
    };
    let alert = bounds(Role::Alert, message);
    let details = bounds(Role::Group, "Request details");
    assert!(
        alert.height() >= 16. * scale
            && alert.y0 >= 0.
            && alert.y1 <= f64::from(height) * scale
            && details.height() >= 24. * scale
            && details.y0 >= alert.y1 - 1.,
        "alert {alert:?} and details {details:?} at {width} × {height}"
    );
    details.y1 / scale
}

fn form_context(view: &Entity<AgentSurface>, win: &mut VisualTestContext, reason: &str, height: f32) {
    let consequence = if reason == "choose-thread" {
        "This turn can read the thread you choose."
    } else {
        "The note will be available to the project."
    };
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        tree.nodes.iter().any(|(_, node)| node.label().is_some_and(|label| {
            label.contains("Books") && label.contains("Thread second") && label.contains(consequence)
        })),
        "missing {reason} decision context at {height}"
    );
    visit_back(view, win, 420., height);
}

fn visit_back(view: &Entity<AgentSurface>, win: &mut VisualTestContext, width: f32, height: f32) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert_eq!(
        tree.nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button && node.label() == Some("Back to where you left off"))
            .count(),
        1,
        "Back at {width} × {height}"
    );
    let back = control_bounds(view, win, "request-back").unwrap();
    assert!(
        back.top() >= px(0.)
            && back.bottom() <= px(height)
            && back.left() >= px(0.)
            && back.right() <= px(width)
            && back.size.height >= px(24.),
        "Back at {width} × {height}: {back:?}"
    );
}

fn visit_form(view: &Entity<AgentSurface>, win: &mut VisualTestContext, reason: &str, request: Value) {
    deliver(view, win, projects());
    let mut threads = waiting_threads(false, true);
    threads["threads"][2]["decisions"] = json!([{
        "link":{"thread":"second","turn":1,"target":{"kind":"request","id":"same"}},
        "origin":"thread","reason":reason,"project":"two","project_name":"Books"
    }]);
    deliver(view, win, threads);
    win.simulate_input("My unrelated draft");
    win.simulate_keystrokes("ctrl-shift-l");
    let mut reply = request_source("second");
    reply["source"]["turns"][0]["requests"][0] = request;
    deliver(view, win, reply);
}

#[gpui::test]
fn escape_on_back_never_answers_the_form_being_visited(cx: &mut TestAppContext) {
    bind(cx);
    for (reason, request) in [
        (
            "private-input",
            json!({"request":"same","kind":"request_secret","title":"Example sign-in","state":"waiting",
            "secret":{"reason":"Connect to the service","expires_at":4102444800_i64,"ttl_seconds":86400,
            "fields":[{"name":"code","label":"Code"}]}}),
        ),
        (
            "choose-thread",
            json!({"request":"same","kind":"request_thread","title":"Compare with the draft",
            "state":"waiting","choice":{"search":null}}),
        ),
        (
            "keep-note",
            json!({"request":"same","kind":"keep_note","title":"Keep this note?","state":"waiting",
            "note":{"kind":"fact","text":"The printer needs A4.","source":"https://example.org/printer"}}),
        ),
    ] {
        for height in [460., 160.] {
            let model = new_thread_before_inventory(cx);
            let (tx, commands) = CommandSender::capture_commands();
            model.update(cx, |m, _| m.agent_tx = Some(tx));
            let (view, win) =
                cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 320., false, cx));
            win.simulate_resize(size(px(320.), px(height)));
            win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
            visit_form(&view, win, reason, request.clone());
            assert!(model.read_with(win, |m, _| m.agent.render_snapshot().decision.is_some()));
            super::super::focus_button(win, "Back to where you left off");
            win.simulate_keystrokes("escape");
            win.run_until_parked();
            assert!(
                !commands.try_iter().any(|cmd| matches!(
                    cmd,
                    AgentCommand::AnswerSecret { .. }
                        | AgentCommand::AnswerQuestion { .. }
                        | AgentCommand::Answer { .. }
                        | AgentCommand::Send { .. }
                )),
                "{reason} at {height}"
            );
        }
    }
}

fn refused_form(cx: &mut TestAppContext, reason: &str, request: Value, button: &str, message: &str) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (tx, commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| m.agent_tx = Some(tx));
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 420., false, cx));
    win.simulate_resize(size(px(420.), px(290.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    visit_form(&view, win, reason, request);
    assert!(model.read_with(win, |m, _| m.agent.render_snapshot().decision.is_some()));
    for retry in [false, true] {
        if retry {
            deliver(
                &view,
                win,
                json!({"reply":"error","code":"invalid-answer","message":message,"request":"same"}),
            );
        }
        let frame = |win: &mut VisualTestContext| {
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
        };
        for height in [
            220., 240., 260., 276., 300., 302., 308., 338., 350., 376., 400., 412., 420., 460., 290.,
        ] {
            win.simulate_resize(size(px(420.), px(height)));
            if retry {
                let bottom = refusal_bounds(win, 420., height, message);
                let submit = control_bounds(&view, win, button).unwrap();
                assert!(
                    submit.bottom() <= px(height) && f64::from(f32::from(submit.top())) >= bottom - 1.,
                    "{reason} at {height}: {submit:?}, {bottom}"
                );
            } else {
                frame(win);
            }
            form_context(&view, win, reason, height);
        }
        if reason == "choose-thread" {
            click_drawer_control(&view, win, "thread-search:same");
            win.simulate_keystrokes("down");
            frame(win);
            view.read_with(win, |v, _| {
                assert!(v.decision_focus().unwrap().threads.as_ref().unwrap().chosen.is_some());
            });
        } else {
            for _ in 0..10 {
                if control_bounds(&view, win, "note-ask-more").is_none() {
                    break;
                }
                click_drawer_control(&view, win, "note-ask-more");
                frame(win);
                frame(win);
            }
            assert!(control_bounds(&view, win, "note-ask-more").is_none());
        }
        click_drawer_control(&view, win, button);
        let sent: Vec<_> = commands
            .try_iter()
            .filter(|cmd| matches!(cmd, AgentCommand::AnswerQuestion { .. } | AgentCommand::Answer { .. }))
            .collect();
        assert!(
            matches!(sent.as_slice(), [AgentCommand::AnswerQuestion {thread, request, ..}] if thread == "second" && request == "same"),
            "{reason} retry {retry}: {sent:?}"
        );
    }
    deliver(
        &view,
        win,
        json!({"reply":"error","code":"invalid-answer","message":message,"request":"same"}),
    );
    refusal_bounds(win, 420., 290., message);
    click_drawer_control(&view, win, "request-back");
    win.run_until_parked();
    model.read_with(win, |m, _| {
        assert!(m.agent.render_snapshot().decision.is_none());
        assert_eq!(m.agent.current_draft(), "My unrelated draft");
    });
    assert!(!commands.try_iter().any(|cmd| matches!(
        cmd,
        AgentCommand::AnswerQuestion { .. } | AgentCommand::Answer { .. } | AgentCommand::Send { .. }
    )));
}

#[gpui::test]
fn a_short_thread_visit_explains_a_refused_choice_before_retry(cx: &mut TestAppContext) {
    refused_form(
        cx,
        "choose-thread",
        json!({"request":"same","kind":"request_thread","title":"Compare with the draft","state":"waiting",
        "choice":{"search":null}}),
        "thread-allow:same",
        "The Agent can't be given that thread. Choose another.",
    );
}

#[gpui::test]
fn a_short_note_visit_explains_a_refused_note_before_retry(cx: &mut TestAppContext) {
    refused_form(
        cx,
        "keep-note",
        json!({"request":"same","kind":"keep_note","title":"Keep this note?","state":"waiting",
        "note":{"kind":"fact","text":"The printer needs A4.","source":"https://example.org/printer"}}),
        "note-keep:same",
        "Choose another source.",
    );
}

#[gpui::test]
fn short_question_visits_keep_the_prompt_options_and_submission_in_reach(cx: &mut TestAppContext) {
    bind(cx);
    for child in [false, true] {
        let model = new_thread_before_inventory(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| m.agent_tx = Some(tx));
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(340.), px(240.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        let mut threads = waiting_threads(child, !child);
        let (slot, owner, origin, project) = if child {
            (1, "child", "delegate", "one")
        } else {
            (2, "second", "thread", "two")
        };
        threads["threads"][slot]["decisions"] = json!([{
            "link":{"thread":owner,"turn":1,"target":{"kind":"request","id":"same"}},
            "origin":origin,"reason":"question","project":project,"project_name":"Books"
        }]);
        deliver(&view, win, threads);
        win.simulate_keystrokes("ctrl-shift-l");
        let mut reply = request_source(owner);
        reply["source"]["turns"][0]["requests"][0]["questions"][0]["options"] =
            json!([{"id":"notes","label":"Notes"},{"id":"index","label":"Index"}]);
        deliver(&view, win, reply);
        for (width, height) in [
            (340., 240.),
            (340., 268.),
            (340., 290.),
            (340., 320.),
            (340., 341.),
            (340., 342.),
            (360., 375.),
            (360., 376.),
            (360., 396.),
            (360., 415.),
            (360., 416.),
            (360., 448.),
            (360., 544.),
            (320., 200.),
            (213., 133.),
        ] {
            win.simulate_resize(size(px(width), px(height)));
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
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
            assert!(
                details.height() >= 30. * scale && details.y0 >= 0.,
                "{details:?} on {owner} at {width} × {height}"
            );
            let first = win.debug_bounds("first-question-option").unwrap();
            if height >= 240. {
                assert!(
                    f64::from(f32::from(first.top())) * scale >= details.y0
                        && f64::from(f32::from(first.bottom())) * scale <= details.y1 + 1.,
                    "{first:?} outside {details:?} on {owner} at {width} × {height}"
                );
            }
            for key in std::iter::once("submit-answer").chain((!child).then_some("stop")) {
                let bounds = control_bounds(&view, win, key)
                    .unwrap_or_else(|| panic!("missing {key}, {owner} at {width} × {height}"));
                assert!(
                    bounds.left() >= px(0.)
                        && bounds.right() <= px(width)
                        && f64::from(f32::from(bounds.top())) * scale >= details.y1 - 1.
                        && bounds.bottom() <= px(height),
                    "{key} on {owner} at {width} × {height}, {bounds:?}"
                );
            }
        }
        win.simulate_resize(size(px(340.), px(342.)));
        win.run_until_parked();
        win.simulate_input("Notes");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert!(commands.try_iter().any(|cmd| matches!(cmd,
            AgentCommand::AnswerQuestion { thread, request, .. } if thread == owner && request == "same"
        )));
        refuse_answer(&view, win);
        for (width, height) in [(340., 342.), (340., 240.), (320., 180.), (213., 133.), (360., 544.)] {
            win.simulate_resize(size(px(width), px(height)));
            let bottom = refused_details(win, width, height);
            visit_back(&view, win, width, height);
            let submit = control_bounds(&view, win, "submit-answer").unwrap();
            assert!(submit.bottom() <= px(height) && f64::from(f32::from(submit.top())) >= bottom - 1.);
            let pending = model.read_with(win, |m, _| m.agent.pending_question().unwrap().clone());
            assert!(!pending.sending);
            assert_eq!(pending.custom_answer, "Notes");
        }
        win.simulate_input(&"\nInclude the last page.".repeat(10));
        for height in [415., 460., 480., 544., 580., 600.] {
            win.simulate_resize(size(px(420.), px(height)));
            let bottom = refused_details(win, 420., height);
            let submit = control_bounds(&view, win, "submit-answer").unwrap();
            assert!(
                submit.bottom() <= px(height) && f64::from(f32::from(submit.top())) >= bottom - 1.,
                "{owner} at {height}, {submit:?}"
            );
        }
        win.simulate_keystrokes("ctrl-a");
        win.simulate_input("Notes");
        win.simulate_resize(size(px(213.), px(133.)));
        model.update(win, |m, _| m.agent.handle_intent(AgentIntent::AskToggleCollapsed));
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.role() == Role::Alert && n.label() == Some(UNCONFIRMED_HELPER))
        );
        assert!(tree.nodes.iter().any(|(_, n)| n.role() == Role::Group
            && n.label().is_some_and(|label| label.contains("Books")
                && label.contains(owner)
                && label.contains("Your answer goes to this thread."))));
        visit_back(&view, win, 213., 133.);
        model.update(win, |m, _| m.agent.handle_intent(AgentIntent::AskToggleCollapsed));
        win.run_until_parked();
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let retries: Vec<_> = commands
            .try_iter()
            .filter(|cmd| matches!(cmd, AgentCommand::AnswerQuestion { .. } | AgentCommand::Answer { .. }))
            .collect();
        assert!(
            matches!(retries.as_slice(), [AgentCommand::AnswerQuestion { thread, request, responses }]
            if thread == owner && request == "same" && responses["part"] == "Notes")
        );
        win.simulate_resize(size(px(320.), px(180.)));
        refuse_answer(&view, win);
        refused_details(win, 320., 180.);
        click_drawer_control(&view, win, "request-back");
        win.run_until_parked();
        assert!(model.read_with(win, |m, _| m.agent.render_snapshot().decision.is_none()));
        assert!(!commands.try_iter().any(|cmd| matches!(
            cmd,
            AgentCommand::AnswerQuestion { .. } | AgentCommand::Answer { .. } | AgentCommand::Send { .. }
        )));
    }
}

#[gpui::test]
fn the_shortest_decision_visits_leave_room_to_answer(cx: &mut TestAppContext) {
    bind(cx);
    for (width, height) in [
        (320., 200.),
        (320., 180.),
        (340., 224.),
        (340., 240.),
        (360., 299.),
        (340., 320.),
        (213., 133.),
        (256., 160.),
    ] {
        let model = new_thread_before_inventory(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| m.agent_tx = Some(tx));
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(height)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        let link = json!({"thread":"parent","turn":1,"request":"ask"});
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[{
                "thread":"parent","title":"Run","project":"one","turns":1,"working":true,"waiting":true,
                "pending":[{"link":link,"title":"Check the build"}],
                "decisions":[{"link":{"thread":"parent","turn":1,"target":{"kind":"request","id":"ask"}},
                    "origin":"thread","reason":"command","project":"one","project_name":"Books"}]
            }]}),
        );
        win.simulate_keystrokes("ctrl-shift-l");
        let mut record = super::super::asks::compact_permission(false);
        record.as_object_mut().unwrap().remove("reply");
        deliver(
            &view,
            win,
            json!({"reply":"request-source","link":link,"source":record}),
        );
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        assert!(model.read_with(win, |m, _| m.agent.render_snapshot().decision.is_some()));
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let bounds = |role, label: Option<&str>| {
            tree.nodes
                .iter()
                .map(|(_, node)| node)
                .find(|node| node.role() == role && label.is_none_or(|text| node.label() == Some(text)))
                .unwrap()
                .bounds()
                .unwrap()
        };
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label().is_some_and(|label| label.contains("Books")
                    && label.contains("Thread parent")
                    && label.contains("run the command shown"))),
            "missing decision at {width} × {height}"
        );
        let details = bounds(Role::Group, Some("Request details"));
        let field = bounds(Role::MultilineTextInput, None);
        let scale = f64::from(win.update(|w, _| w.scale_factor()));
        assert!(
            details.height() >= 24. * scale && details.y0 >= 0.,
            "{width} × {height}, {details:?}"
        );
        for key in ["answer:ask:once", "answer:ask:always", "answer:ask:no"] {
            let b = control_bounds(&view, win, key).unwrap();
            assert!(
                b.left() >= px(0.)
                    && b.right() <= px(width)
                    && b.size.height >= px(24.)
                    && f64::from(f32::from(b.top())) * scale >= details.y1 - 1.
                    && f64::from(f32::from(b.bottom())) * scale <= field.y0 + 1.,
                "{key} at {width} × {height}, {b:?}, {details:?}, {field:?}"
            );
        }
        let stop = control_bounds(&view, win, "stop").unwrap();
        assert!(stop.bottom() <= px(height) && stop.right() <= px(width));
        win.simulate_keystrokes("alt-1");
        win.run_until_parked();
        assert!(
            commands
                .try_iter()
                .any(|cmd| matches!(cmd, AgentCommand::Answer { thread, request, answer }
            if thread == "parent" && request == "ask" && answer == "once"))
        );
        refuse_answer(&view, win);
        let bottom = refused_details(win, width, height);
        visit_back(&view, win, width, height);
        for key in ["answer:ask:once", "answer:ask:always", "answer:ask:no", "stop"] {
            let b = control_bounds(&view, win, key).unwrap();
            assert!(
                b.bottom() <= px(height)
                    && b.right() <= px(width)
                    && b.size.height >= px(24.)
                    && f64::from(f32::from(b.top())) >= bottom - 1.,
                "{key} at {width} × {height}, {b:?}"
            );
        }
        win.simulate_keystrokes("alt-3");
        win.run_until_parked();
        assert!(
            commands
                .try_iter()
                .any(|cmd| matches!(cmd, AgentCommand::Answer { thread, request, answer }
            if thread == "parent" && request == "ask" && answer == "no")),
            "{width} × {height}"
        );
        refuse_answer(&view, win);
        refused_details(win, width, height);
        click_drawer_control(&view, win, "request-back");
        win.run_until_parked();
        assert!(model.read_with(win, |m, _| m.agent.render_snapshot().decision.is_none()));
        assert!(!commands.try_iter().any(|cmd| matches!(
            cmd,
            AgentCommand::AnswerQuestion { .. } | AgentCommand::Answer { .. } | AgentCommand::Send { .. }
        )));
    }
}

#[gpui::test]
fn a_short_question_opened_from_its_thread_keeps_a_refused_answer_and_the_retry(cx: &mut TestAppContext) {
    bind(cx);
    for owner in ["child", "second"] {
        let model = new_thread_before_inventory(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| m.agent_tx = Some(tx));
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 340., false, cx));
        win.simulate_resize(size(px(340.), px(290.)));
        deliver(&view, win, projects());
        deliver(&view, win, waiting_threads(owner == "child", owner == "second"));
        model.update(win, |m, _| {
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open(owner.into())))
        });
        let mut history = request_source(owner)["source"].take();
        history["reply"] = json!("resumed");
        deliver(&view, win, history);
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Notes");
        let submitted = || {
            commands.try_iter().any(|cmd| {
                matches!(cmd,
                    AgentCommand::AnswerQuestion { thread, request, .. } if thread == owner && request == "same"
                )
            })
        };
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert!(submitted());
        refuse_answer(&view, win);
        let bottom = refused_details(win, 340., 290.);
        let submit = control_bounds(&view, win, "submit-answer").unwrap();
        assert!(submit.bottom() <= px(290.) && f64::from(f32::from(submit.top())) >= bottom - 1.);
        let pending = model.read_with(win, |m, _| m.agent.pending_question().unwrap().clone());
        assert!(!pending.sending);
        assert_eq!(pending.custom_answer, "Notes");
        click_drawer_control(&view, win, "submit-answer");
        assert!(submitted());
    }
}

#[gpui::test]
fn two_held_groups_from_one_thread_have_two_choices_and_one_owner(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, inventory(true));
    let mut row = holder();
    let mut second = row["decisions"][0].clone();
    second["link"]["target"]["group"] = json!("index");
    row["decisions"].as_array_mut().unwrap().push(second);
    deliver(&view, win, json!({"event":"threads","threads":[row]}));
    win.simulate_keystrokes("ctrl-l");
    assert!(has(win, Role::Status, "1 on hold"));
    click_drawer_control(&view, win, "held");
    for id in ["waiting:reader:1:recovery:check:4", "waiting:reader:1:recovery:index:4"] {
        assert!(control_bounds(&view, win, id).is_some(), "{id}");
    }
    assert!(has(win, Role::Status, "Threads with results on hold · 1"));
}

#[gpui::test]
fn decisions_opened_beside_a_draft_return_to_the_same_keyboard_row(cx: &mut TestAppContext) {
    bind(cx);
    for (width, chooser, filter) in [
        (1024., false, false),
        (1024., true, false),
        (1024., true, true),
        (940., false, false),
        (940., true, true),
    ] {
        let model = new_thread_before_inventory(cx);
        let (tx, _commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| {
            m.agent.handle_event(parse_agent_event(&inventory(true)).unwrap());
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::NewInProject("notes".into())));
            m.agent_tx = Some(tx);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep this paragraph");
        let mut threads = if chooser {
            vec![holder(), question()]
        } else {
            vec![holder()]
        };
        threads.push(json!({"thread":"planner","title":"Plan","state":"done","turns":2}));
        deliver(&view, win, json!({"event":"threads","threads":threads}));
        if filter {
            win.update(|w, cx| w.focus(&view.read(cx).filter_input.focus_handle(cx), cx));
            win.simulate_input("Notes");
        } else {
            win.simulate_keystrokes("ctrl-l down");
        }
        win.run_until_parked();
        let row = |win: &mut VisualTestContext| {
            win.update(|w, cx| {
                let v = view.read(cx);
                v.navigation().place(Some(w), &v.filter_input, cx).focus
            })
        };
        let origin = row(win).expect("keyboard row");
        assert_eq!(origin == "filter", filter);
        assert!(!model.read_with(win, |m, _| m.agent.state().list_view()));
        win.simulate_keystrokes("ctrl-shift-l");
        if chooser {
            win.simulate_keystrokes("down enter");
        }
        deliver(&view, win, visit());
        deliver(
            &view,
            win,
            json!({"reply":"task-parent","thread":"reader","parent":{
                "thread":"planner","turns":[{"turn":2,"message":"Plan the work","state":"done","answer":"Ready"}]
            }}),
        );
        win.run_until_parked();
        assert!(has(win, Role::Button, "Resume · Check the list"));
        assert!(has(win, Role::Button, "Back to where you left off"));
        if width < 1024. {
            assert!(has(win, Role::Button, "Threads"));
        }
        view.read_with(win, |v, _| {
            assert!(v.frame.borrow().parent_area.is_some());
            assert_eq!(v.navigation().list_shown, width >= 1024.);
        });
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        assert_eq!(
            model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
            "Keep this paragraph"
        );
        assert_eq!(row(win).as_deref(), Some(origin.as_str()), "{width} {filter}");
    }
}

#[gpui::test]
fn decision_back_restores_the_activity_button_only_while_it_is_available(cx: &mut TestAppContext) {
    bind(cx);
    for (available, narrow) in [(true, false), (false, false), (true, true)] {
        let model = new_thread_before_inventory(cx);
        let (tx, _commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| {
            m.agent.handle_event(parse_agent_event(&inventory(true)).unwrap());
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::NewInProject("notes".into())));
            m.agent_tx = Some(tx);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1024., false, cx));
        win.simulate_resize(size(px(1024.), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep this paragraph");
        deliver(&view, win, json!({"event":"threads","threads":[holder()]}));
        win.update(|w, cx| w.focus(&view.read(cx).filter_input.focus_handle(cx), cx));
        let button = "Open thread with a result on hold";
        for _ in 0..25 {
            win.simulate_keystrokes("tab");
            if focused(win) == button {
                break;
            }
        }
        assert_eq!(focused(win), button);
        win.simulate_keystrokes("enter");
        deliver(&view, win, visit());
        assert!(has(win, Role::Button, "Resume · Check the list"));
        if !available {
            deliver(
                &view,
                win,
                json!({"event":"threads","threads":[{"thread":"reader","title":"Review","state":"done","turns":1}]}),
            );
        }
        if narrow {
            win.simulate_resize(size(px(420.), px(760.)));
            win.run_until_parked();
            view.read_with(win, |v, _| assert!(!v.navigation().list_shown));
        }
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        if available && !narrow {
            assert_eq!(focused(win), button);
        } else {
            win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
            if narrow {
                win.simulate_resize(size(px(1024.), px(760.)));
                win.run_until_parked();
                win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
            }
        }
        assert_eq!(
            model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
            "Keep this paragraph"
        );
    }
}

#[gpui::test]
fn opening_the_origin_directly_forgets_sidebar_focus_on_the_next_list_visit(cx: &mut TestAppContext) {
    bind(cx);
    for opened in [true, false] {
        let model = new_thread_before_inventory(cx);
        let (tx, _commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| {
            m.agent.handle_event(parse_agent_event(&inventory(true)).unwrap());
            m.agent_tx = Some(tx);
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open("notes".into())));
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1024., false, cx));
        win.simulate_resize(size(px(1024.), px(760.)));
        let origin = json!({"reply":"resumed","thread":"notes","turns":[{"turn":1,"message":"First","state":"done","answer":"Ready"}]});
        deliver(&view, win, origin.clone());
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[{"thread":"notes","title":"Notes","turns":1,"state":"done"},holder()]}),
        );
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_keystrokes("ctrl-l down");
        win.update(|w, cx| assert!(view.read(cx).navigation().sidebar_focused(w, cx)));
        win.simulate_keystrokes("ctrl-shift-l");
        assert!(model.read_with(win, |m, _| m.agent.opening_request()));
        if opened {
            deliver(&view, win, visit());
            assert!(has(win, Role::Button, "Resume · Check the list"));
            click_drawer_control(&view, win, "thread:notes");
            deliver(&view, win, origin);
        }
        assert!(!model.read_with(win, |m, _| m.agent.visiting_activity()));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("/threads");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        assert!(!model.read_with(win, |m, _| m.agent.state().list_view()));
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    }
}

#[gpui::test]
fn canceling_the_chooser_does_not_arm_the_conversations_stop(cx: &mut TestAppContext) {
    bind(cx);
    for turn in [2, 1] {
        let model = new_thread_before_inventory(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| {
            m.agent.handle_event(parse_agent_event(&inventory(true)).unwrap());
            m.agent_tx = Some(tx);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 420., false, cx));
        win.simulate_resize(size(px(420.), px(760.)));
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"parent","title":"Finish","working":true,"turns":1},holder(),question()
            ]}),
        );
        model.update(win, |m, _| {
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open("parent".into())))
        });
        let working = |turn| {
            json!({"reply":"resumed","thread":"parent","working":true,
            "turns":[{"turn":turn,"state":"working","message":"Watch the build","mode":"ask-first"}]})
        };
        deliver(&view, win, working(1));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        super::super::focus_button(win, "Stop");
        assert_eq!(focused(win), "Stop");
        win.simulate_keystrokes("ctrl-shift-l");
        assert!(has(win, Role::Status, "Waiting for you · 2"));
        deliver(&view, win, working(turn));
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        let returned = focused(win);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let stopped = commands.try_iter().any(|cmd| matches!(cmd, AgentCommand::Stop { .. }));
        assert!(
            !stopped && returned != "Stop",
            "turn {turn}: {returned}, stopped {stopped}"
        );
    }
}

#[derive(Debug, Clone, Copy)]
enum StopOrigin {
    Sidebar,
    List,
    Chooser,
    Cancel,
}

fn after_stop_visit(
    cx: &mut TestAppContext,
    origin: StopOrigin,
    turn: u64,
    child: bool,
    queued: bool,
    was_queued: bool,
) -> (Option<String>, bool) {
    use crate::agent::{AgentController, controller::DraftArchive};
    let list = matches!(origin, StopOrigin::List);
    let chooser = matches!(origin, StopOrigin::Chooser | StopOrigin::Cancel);
    let model = if list {
        let model = drawer_test_model(cx);
        let mut saved = DraftArchive {
            listed: true,
            ..Default::default()
        };
        saved.history.list.focus = Some("thread:manual".into());
        model.update(cx, |m, _| {
            m.agent = AgentController::restore(saved, 18);
            m.agent.handle_event(connected_before_first_model());
            m.agent.handle_intent(AgentIntent::DrawerOpened);
        });
        model
    } else {
        new_thread_before_inventory(cx)
    };
    let (tx, commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&inventory(true)).unwrap());
        m.agent_tx = Some(tx);
    });
    let width = if list { 360. } else { 1024. };
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
    win.simulate_resize(size(px(width), px(760.)));
    win.update(|w, cx| {
        let v = view.read(cx);
        let focus = if list {
            v.focus.clone()
        } else {
            v.input.focus_handle(cx)
        };
        w.focus(&focus, cx);
    });
    let threads = |turn, child: bool, queued| {
        let mut rows = vec![
            holder(),
            json!({"thread":"manual","title":"Outline","working":true,"turns":turn,"queued":queued}),
        ];
        if chooser {
            rows.push(question());
        }
        if child {
            rows.push(json!({"thread":"second", "working":true, "turns":1,
                "parent":{"thread":"manual","turn":1,"group":"new","task":"part","access":"files-only"}}));
        }
        json!({"event":"threads","threads":rows})
    };
    deliver(&view, win, threads(1, false, was_queued));
    assert_eq!(model.read_with(win, |m, _| m.agent.state().list_view()), list);
    if !list {
        win.simulate_keystrokes("ctrl-l");
    }
    for _ in 0..24 {
        if focused(win) == "Stop Outline" {
            break;
        }
        win.simulate_keystrokes("down");
    }
    assert_eq!(focused(win), "Stop Outline");
    win.simulate_keystrokes("ctrl-shift-l");
    if chooser {
        deliver(&view, win, threads(turn, child, queued));
        if matches!(origin, StopOrigin::Cancel) {
            win.simulate_keystrokes("escape");
        } else {
            win.simulate_keystrokes("down enter");
        }
    }
    if !matches!(origin, StopOrigin::Cancel) {
        deliver(&view, win, visit());
        assert!(has(win, Role::Button, "Resume · Check the list"));
        if !chooser {
            deliver(&view, win, threads(turn, child, queued));
        }
        win.simulate_keystrokes("alt-left");
    }
    win.run_until_parked();
    assert_eq!(model.read_with(win, |m, _| m.agent.state().list_view()), list);
    let row = win.update(|w, cx| {
        let v = view.read(cx);
        v.navigation().place(Some(w), &v.filter_input, cx).focus
    });
    win.simulate_keystrokes("enter");
    (
        row,
        commands.try_iter().any(|cmd| matches!(cmd, AgentCommand::Stop { .. })),
    )
}

#[gpui::test]
fn returning_from_a_decision_lands_on_the_thread_without_arming_stop(cx: &mut TestAppContext) {
    bind(cx);
    use StopOrigin::{Cancel, Chooser, List, Sidebar};
    let mut failures = Vec::new();
    for (origin, turn, child, queued, was_queued) in [
        (List, 2, false, false, false),
        (Chooser, 2, false, false, false),
        (Cancel, 2, false, false, false),
        (Sidebar, 1, false, true, true),
        (Sidebar, 1, false, false, false),
        (Sidebar, 2, false, false, false),
        (Sidebar, 1, true, false, false),
        (Sidebar, 1, false, true, false),
    ] {
        let (row, stopped) = after_stop_visit(cx, origin, turn, child, queued, was_queued);
        if stopped || row.as_deref() != Some("thread:manual") {
            failures.push((origin, turn, child, queued, was_queued, row, stopped));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[gpui::test]
fn a_list_opened_from_a_visit_preserves_the_new_selection_for_the_next_decision(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (tx, _commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&inventory(true)).unwrap());
        m.agent_tx = Some(tx);
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(720.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, json!({"event":"threads","threads":[holder()]}));
    win.simulate_keystrokes("ctrl-shift-l");
    deliver(&view, win, visit());
    assert!(has(win, Role::Button, "Resume · Check the list"));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Make a plan");
    win.simulate_keystrokes("end shift-left shift-left shift-left shift-left");
    let mut editor = holder();
    editor["thread"] = json!("editor");
    editor["decisions"][0]["link"]["thread"] = json!("editor");
    let mut source = visit();
    source["link"]["thread"] = json!("editor");
    source["source"]["thread"] = json!("editor");
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[editor,{"thread":"reader","title":"Review","state":"done","turns":1}]}),
    );
    win.simulate_keystrokes("ctrl-l");
    assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
    win.simulate_keystrokes("ctrl-shift-l");
    deliver(&view, win, source);
    assert!(model.read_with(win, |m, _| m.agent.state().thread() == Some("editor")));
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "Make a plan"
    );
    win.simulate_input("summary");
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "Make a summary"
    );
}

#[gpui::test]
fn an_empty_filtered_return_cannot_take_focus_when_the_row_reappears(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (tx, _commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&inventory(true)).unwrap());
        m.agent_tx = Some(tx);
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1024., false, cx));
    win.simulate_resize(size(px(1024.), px(760.)));
    let threads = |title| json!({"event":"threads","threads":[holder(), {"thread":"manual","title":title,"turns":1,"state":"done"}]});
    deliver(&view, win, threads("Bibliography"));
    win.update(|w, cx| w.focus(&view.read(cx).filter_input.focus_handle(cx), cx));
    win.simulate_input("Bibliography");
    win.run_until_parked();
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_keystrokes("ctrl-l");
    let row = |win: &mut VisualTestContext| {
        win.update(|w, cx| {
            let v = view.read(cx);
            v.navigation().place(Some(w), &v.filter_input, cx).focus
        })
    };
    for _ in 0..8 {
        if row(win).as_deref() == Some("thread:manual") {
            break;
        }
        win.simulate_keystrokes("down");
    }
    assert_eq!(row(win).as_deref(), Some("thread:manual"));
    win.simulate_keystrokes("ctrl-shift-l");
    deliver(&view, win, visit());
    assert!(has(win, Role::Button, "Resume · Check the list"));
    deliver(&view, win, threads("References"));
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert!(control_bounds(&view, win, "thread:manual").is_none());
    win.update(|w, cx| w.focus(&view.read(cx).filter_input.focus_handle(cx), cx));
    win.simulate_keystrokes("ctrl-a backspace");
    win.run_until_parked();
    assert!(control_bounds(&view, win, "thread:manual").is_some());
    assert_eq!(row(win).as_deref(), Some("filter"));
}
