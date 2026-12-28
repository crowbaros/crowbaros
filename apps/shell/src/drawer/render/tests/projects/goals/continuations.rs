use super::super::super::forks::tab_to;
use super::*;

#[gpui::test]
fn goal_handoff_reads_evidence_by_turn_without_replacing_the_draft(cx: &mut TestAppContext) {
    bind(cx);
    let model = drawer_test_model(cx);
    let (tx, commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent = conversation();
        m.agent_tx = Some(tx);
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(720.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Check this draft");
    win.simulate_keystrokes("ctrl-shift-g");
    win.run_until_parked();
    let query = commands
        .try_iter()
        .find_map(|cmd| match cmd {
            AgentCommand::ProjectGoals(query) => Some(query),
            _ => None,
        })
        .unwrap();
    let mut reply = page(&query, 1);
    reply["status"] = json!({"g-map":{"kind":"review","next":"Check the evidence.",
        "decisions":[{"thread":"t-1","turn":2,"request":"r-answer"}],
        "evidence":[{"kind":"file","state":"stale","path":"proof.pdf","thread":"t-1","turn":2,"revision":1},
                    {"kind":"note","state":"unavailable","thread":"t-1","turn":1,"revision":1}]}});
    deliver(&view, win, reply);
    assert!(has(win, Role::Status, "Lever observed proof.pdf · Stale"));
    assert!(has(win, Role::Status, "Agent read a project note · Unavailable"));
    assert!(has(win, Role::Link, "Answered request · Turn 2"));
    tab_to(win, "Evidence · Turn 2 · Revision 1");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let visit = commands
        .try_iter()
        .find_map(|cmd| match cmd {
            AgentCommand::OpenGoalSource(read) => Some(read),
            _ => None,
        })
        .unwrap();
    assert_eq!(visit.link.turn, 2);
    assert!(matches!(
        visit.link.target,
        crowbar_protocol::lever::GoalDestination::Evidence { index: 0 }
    ));
    model.read_with(win, |m, _| assert_eq!(m.agent.current_draft(), "Check this draft"));
}

#[gpui::test]
fn goal_continuation_refreshes_the_reason_and_links_the_return_without_replacing_a_draft(cx: &mut TestAppContext) {
    bind(cx);
    for theme in [nullkeel_light(), nullkeel_dark()] {
        let model = drawer_test_model(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| {
            m.agent = conversation();
            m.agent_tx = Some(tx);
            let mut catalog = crate::theme_catalog::showing(&theme);
            catalog.active.text_size = super::super::super::text_size(20);
            m.themes = Some(catalog);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep this draft");
        win.run_until_parked();
        let _ = commands.try_iter().count();
        win.simulate_keystrokes("ctrl-shift-g");
        for (state, label, reason) in [
            ("waiting", "Waiting", "Waiting for a proof."),
            ("pending", "Pending", "Ready after your message."),
            ("held", "Held", "Check what took effect."),
            ("blocked", "Blocked", "Check the failing test."),
            ("returned", "Returned", "Check the original."),
        ] {
            if state != "waiting" {
                deliver(
                    &view,
                    win,
                    json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1"}),
                );
            }
            win.run_until_parked();
            let query = commands
                .try_iter()
                .find_map(|cmd| match cmd {
                    AgentCommand::ProjectGoals(query) => Some(query),
                    _ => None,
                })
                .unwrap();
            let mut reply = page(&query, 1);
            let target = if state == "returned" { Some(2) } else { None };
            reply["goals"][0]["continuations"] = json!([{
                "wait":"w-proof","revision":1,"thread":"t-1","source_turn":1,"return_turn":target,
                "state":state,"reason":reason,"folder":"/work/Books","copy":"c-one","observed":"9 bytes."
            }]);
            deliver(&view, win, reply);
            let expected =
                format!("{label} · {reason}\nObserved · 9 bytes.\nRevision 1 · Turn 1 · Copy c-one · /work/Books");
            assert!(has(win, Role::Status, &expected), "{expected}");
            let action = if target.is_some() {
                "Open return · Turn 2"
            } else {
                "Open request · Turn 1"
            };
            assert!(has(win, Role::Link, action), "{action}");
            if state == "waiting" {
                tab_to(win, action);
            }
            focus_is(win, action);
            model.read_with(win, |m, _| {
                assert_eq!(m.agent.current_draft(), "Keep this draft");
                assert_eq!(m.agent.project().goals().unwrap().current().unwrap().goal, "g-map");
                assert!(!m.agent.state().harness_started());
            });
        }
        click_drawer_control(&view, win, "goal-return:g-map:1:w-proof:2");
        let visit = commands
            .try_iter()
            .find_map(|cmd| match cmd {
                AgentCommand::OpenGoalSource(read) => Some(read),
                _ => None,
            })
            .unwrap();
        assert_eq!(visit.link.turn, 2);
        assert!(
            matches!(visit.link.target,crowbar_protocol::lever::GoalDestination::Continuation { ref id, wait:true, history:false } if id=="w-proof")
        );
        deliver(
            &view,
            win,
            json!({"reply":"history-source","request":visit.request,"source":{"thread":"t-1","cwd":"/work/Books","turns":[
                {"turn":1,"state":"done","message":"Read the map","answer":"Read."},
                {"turn":2,"state":"done","message":ORIGINAL,"answer":"Ready."}
            ]}}),
        );
        assert!(has(win, Role::Button, "Back to where you left off"));
        model.read_with(win, |m, _| {
            assert!(m.agent.project().goals().is_none());
            assert_eq!(m.agent.state().thread(), Some("t-1"));
            assert_eq!(m.agent.current_draft(), "Keep this draft");
        });
    }
}
