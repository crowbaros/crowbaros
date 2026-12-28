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
        win.simulate_input(" here");
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "Keep this paragraph here");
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
