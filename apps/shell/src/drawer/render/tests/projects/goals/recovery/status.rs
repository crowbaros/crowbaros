use super::*;
use crate::agent::controller::GoalPlace;
use crowbar_protocol::lever::{GoalDestination, GoalLink, OpenGoalSource};

fn current(query: &ProjectGoals, decision: bool) -> Value {
    let mut data = page(query, 1);
    data["status"] = json!({
        "g-map":{"kind":"review","next":"Review this result.",
            "result":{"thread":"t-1","turn":1,"revision":1,"state":"done","excerpt":"Read."},
            "check":{"thread":"t-1","turn":1,"id":"a-one","state":"done"},
            "changes":{"thread":"t-1","turn":1,"files":1,"incomplete":false}},
        "g-key":{"kind":"waiting","next":"Wait for a message."}
    });
    if decision {
        data["status"]["g-key"] = json!({"kind":"decision","next":"Answer a request.",
            "requests":[{"thread":"t-task","turn":1,"request":"same"}]});
    }
    data
}

fn completed(query: &ProjectGoals, start: u64) -> Value {
    let mut result = page(query, 1);
    result["goals"] = json!([]);
    result["next"] = json!(start + 32);
    result["status"] = json!({});
    for n in start..(start + 32) {
        let id = format!("g-old-{n}");
        result["goals"].as_array_mut().unwrap().push(json!({
            "goal":id,"turn":1,"text":format!("Chapter {n}"),"revision":2,"state":"finished",
            "source":"Check chapters","change":"finish","actor":"drawer","changed":5
        }));
        result["status"][&id] = json!({"kind":"finished","next":"Reopen to continue."});
    }
    result
}

fn activity() -> AgentEvent {
    AgentEvent::Activity {
        working: Vec::new(),
        waiting: Vec::new(),
    }
}

fn changed() -> AgentEvent {
    parse_agent_event(&json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1"})).unwrap()
}

fn one_query(effects: Vec<AgentEffect>) -> ProjectGoals {
    let mut queries = effects.into_iter().filter_map(|effect| match effect {
        AgentEffect::SendLeverCommand(AgentCommand::ProjectGoals(query)) => Some(query),
        _ => None,
    });
    let found = queries.next().expect("one read");
    assert!(queries.next().is_none());
    found
}

#[test]
fn goal_status_drawer_finishes_all_pages_under_churn_and_reconciles_to_a_fresh_read() {
    for order in [[activity(), changed()], [changed(), activity()]] {
        let mut agent = conversation();
        agent.handle_intent(AgentIntent::DraftChanged("Keep the draft".into()));
        let mut query = read(act(&mut agent, GoalAction::Open));
        for (index, event) in order.into_iter().enumerate() {
            let effects = agent.handle_event(event);
            assert!(
                !effects
                    .iter()
                    .any(|effect| matches!(effect, AgentEffect::SendLeverCommand(AgentCommand::ProjectGoals(_))))
            );
            let data = completed(&query, index as u64 * 32);
            query = one_query(agent.handle_event(parse_agent_event(&data).unwrap()));
            assert_eq!(query.after, Some((index as u64 + 1) * 32));
        }
        let late = current(&query, true);
        let refresh = one_query(agent.handle_event(parse_agent_event(&late).unwrap()));
        assert_eq!(refresh.after, None);
        let panel = agent.project().goals().unwrap();
        assert_eq!(panel.rows.len(), 66);
        assert_eq!(panel.current().unwrap().goal, "g-key");
        assert_eq!(panel.rows[1].goal, "g-map");
        assert_eq!(panel.rows[2].goal, "g-old-0");
        let settled = current(&refresh, false);
        agent.handle_event(parse_agent_event(&settled).unwrap());
        agent.handle_event(parse_agent_event(&late).unwrap());
        let panel = agent.project().goals().unwrap();
        assert_eq!(panel.selected(), Some(1));
        assert_eq!(panel.current().unwrap().goal, "g-key");
        assert_eq!(agent.current_draft(), "Keep the draft");
        let old = read(act(&mut agent, GoalAction::Reload));
        agent.handle_event(AgentEvent::Disconnected);
        assert!(agent.project().goals().unwrap().status.is_empty());
        let mut connected = connected_before_first_model();
        let AgentEvent::Connected { preserved_thread, .. } = &mut connected else {
            unreachable!()
        };
        *preserved_thread = Some("t-1".into());
        let again = one_query(agent.handle_event(connected));
        agent.handle_event(parse_agent_event(&current(&old, true)).unwrap());
        assert!(!agent.project().goals().unwrap().ready);
        agent.handle_event(parse_agent_event(&current(&again, false)).unwrap());
        let mut fresh = conversation();
        let query = read(act(&mut fresh, GoalAction::Open));
        fresh.handle_event(parse_agent_event(&current(&query, false)).unwrap());
        let fresh = fresh.project().goals().unwrap();
        let panel = agent.project().goals().unwrap();
        assert_eq!(panel.rows, fresh.rows);
        assert_eq!(panel.status, fresh.status);
        assert_eq!(panel.current().unwrap().goal, "g-key");
    }
}

#[test]
fn goal_status_file_reads_leave_the_completed_list_in_place_until_project_work_changes() {
    let mut agent = conversation();
    let query = read(act(&mut agent, GoalAction::Open));
    agent.handle_event(parse_agent_event(&current(&query, false)).unwrap());
    let file =
        json!({"event":"act","thread":"t-1","turn":1,"act":"read","kind":"read","title":"Read page","state":"done"});
    let effects = agent.handle_event(parse_agent_event(&file).unwrap());
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, AgentEffect::SendLeverCommand(AgentCommand::ProjectGoals(_))))
    );
    one_query(agent.handle_event(changed()));
}

#[test]
fn goal_status_stop_uses_the_displayed_revision_while_refreshing_and_ignores_late_pages() {
    let mut agent = conversation();
    let first = read(act(&mut agent, GoalAction::Open));
    agent.handle_event(changed());
    let refresh = one_query(agent.handle_event(parse_agent_event(&current(&first, true)).unwrap()));
    agent.handle_event(activity());
    let page_two = one_query(agent.handle_event(parse_agent_event(&completed(&refresh, 0)).unwrap()));
    let target = GoalTarget::from(agent.project().goals().unwrap().current().unwrap());
    let mut stale = target.clone();
    stale.revision += 1;
    assert!(act(&mut agent, GoalAction::Stop(stale)).is_empty());
    let sent = save(act(&mut agent, GoalAction::Stop(target)));
    assert!(matches!(sent.change, GoalChange::Stop {goal,expected_revision:1} if goal=="g-key"));
    agent.handle_event(parse_agent_event(&current(&page_two, false)).unwrap());
    assert!(agent.project().goals().unwrap().saving());
}

fn resumed_at(thread: &str) -> AgentEvent {
    let mut row = original();
    row["reply"] = json!("resumed");
    row["thread"] = json!(thread);
    row["project"] = json!("one");
    parse_agent_event(&row).unwrap()
}

fn visit_result(agent: &mut AgentController) {
    let query = read(act(agent, GoalAction::Open));
    agent.handle_event(parse_agent_event(&current(&query, false)).unwrap());
    let visit = follow(
        agent,
        GoalLink {
            thread: "t-1".into(),
            turn: 1,
            target: GoalDestination::Result { reply: true },
        },
    );
    agent.handle_event(parse_agent_event(&history(visit.request, original())).unwrap());
    assert!(agent.visiting_activity());
}

fn return_to_status(agent: &mut AgentController) {
    let request = agent
        .handle_intent(AgentIntent::Action(ThreadAction::BackFromVisit))
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::OpenHistory { request, .. }) => Some(request),
            _ => None,
        })
        .expect("return to the goal");
    let query = one_query(agent.handle_event(parse_agent_event(&history(request, original())).unwrap()));
    agent.handle_event(parse_agent_event(&current(&query, false)).unwrap());
    assert_eq!(agent.project().goals().unwrap().current().unwrap().goal, "g-map");
}

#[test]
fn goal_status_visiting_a_source_preserves_the_activity_origin() {
    let mut agent = conversation();
    agent.handle_intent(AgentIntent::Action(ThreadAction::Open("t-2".into())));
    agent.handle_event(resumed_at("t-2"));
    agent.handle_intent(AgentIntent::Action(ThreadAction::VisitActivity("t-1".into())));
    agent.handle_event(resumed_at("t-1"));
    assert!(agent.visiting_activity());
    visit_result(&mut agent);
    return_to_status(&mut agent);
    assert!(agent.visiting_activity());
    agent.handle_intent(AgentIntent::Action(ThreadAction::CancelMakeProject));
    search_and_return(&mut agent);
    assert!(agent.visiting_activity());
    assert!(!agent.visiting_history());
    agent.handle_intent(AgentIntent::Action(ThreadAction::BackFromVisit));
    assert_eq!(agent.state().thread(), Some("t-2"));
}

#[test]
fn goal_status_search_from_a_result_keeps_the_return_to_its_goal() {
    let mut agent = conversation();
    visit_result(&mut agent);
    search_and_return(&mut agent);
    return_to_status(&mut agent);
}

#[test]
fn goal_status_search_return_rechecks_the_project_conversation_on_delivery() {
    let mut agent = conversation();
    visit_result(&mut agent);
    return_to_status(&mut agent);
    agent.handle_intent(AgentIntent::Action(ThreadAction::CancelMakeProject));
    visit_search(&mut agent);
    assert!(agent.history_return().is_some());
    agent.handle_event(
        parse_agent_event(&json!({"event":"threads","threads":[
            {"thread":"t-1","project":"one","title":"Map","cwd":"/work/Books"},
            {"thread":"t-2","project":"one","title":"Independent","cwd":"/work/Books"}
        ]}))
        .unwrap(),
    );
    assert!(agent.history_return().is_none());
    let AgentEvent::Resumed(origin) = resumed_at("t-1") else {
        unreachable!()
    };
    agent.handle_intent(AgentIntent::ReturnHistory(Some(Box::new(origin))));
    assert!(agent.state().list_view());
}

fn visit_search(agent: &mut AgentController) {
    let AgentEvent::Resumed(other) = resumed_at("t-2") else {
        unreachable!()
    };
    let link = crowbar_protocol::lever::HistoryLink {
        thread: "t-2".into(),
        project: Some("one".into()),
        point: None,
        position: None,
    };
    agent.handle_intent(AgentIntent::VisitHistory {
        link,
        source: Box::new(other),
    });
    assert!(agent.visiting_history());
}

fn search_and_return(agent: &mut AgentController) {
    visit_search(agent);
    let AgentEvent::Resumed(origin) = resumed_at("t-1") else {
        unreachable!()
    };
    let link = agent.history_return().expect("return to the search origin");
    assert_eq!(link.thread, "t-1");
    assert_eq!(link.project.as_deref(), Some("one"));
    agent.handle_intent(AgentIntent::ReturnHistory(Some(Box::new(origin))));
    assert_eq!(agent.state().thread(), Some("t-1"));
}

fn open_hit(d: &mut Drawer<'_>) {
    d.keys("ctrl-k");
    d.win.simulate_input("Ready");
    d.win.run_until_parked();
    let search = d
        .commands
        .try_iter()
        .filter_map(|c| match c {
            AgentCommand::SearchHistory(query) => Some(query.request),
            _ => None,
        })
        .last()
        .unwrap();
    deliver(
        &d.view,
        d.win,
        json!({"reply":"history-results","request":search,"page":{"matches":[{
            "link":{"thread":"t-1","project":"one","point":{"turn":2,"message":"reply"},"position":{"offset":0,"text":"Ready"}},
            "excerpt":"Ready."
        }]}}),
    );
    d.keys("enter");
    let AgentCommand::OpenHistory { request, .. } = command(&d.commands) else {
        panic!("open search result")
    };
    let mut reply = history(request, original());
    reply["passage"] = json!({"text":"Ready.", "offset":0,"bytes":6});
    deliver(&d.view, d.win, reply);
    assert!(has(d.win, Role::Button, "Back to results"));
}

fn back_to_hit(d: &mut Drawer<'_>) {
    assert!(has(d.win, Role::Button, "Back to results"));
    d.keys("alt-left");
    let AgentCommand::OpenHistory { request, .. } = command(&d.commands) else {
        panic!("return to search")
    };
    deliver(&d.view, d.win, history(request, original()));
    focus_is(d.win, "Find work or a command");
    d.keys("escape");
}

fn result_inside_search(d: &mut Drawer<'_>) {
    open_hit(d);
    d.keys("ctrl-shift-g");
    deliver_current(d);
    d.keys("o");
    let AgentCommand::OpenGoalSource(visit) = command(&d.commands) else {
        panic!("visit result")
    };
    return_from_result(d, &visit);
    d.keys("escape");
    assert!(has(d.win, Role::Button, "Back to results"));
    d.keys("alt-left");
}

#[gpui::test]
fn goal_status_a_result_inside_search_returns_to_the_same_hit_and_draft_selection(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("escape home shift-right shift-right");
    result_inside_search(&mut d);
    let AgentCommand::OpenHistory { request, .. } = command(&d.commands) else {
        panic!("return to search")
    };
    deliver(&d.view, d.win, history(request, original()));
    focus_is(d.win, "Find work or a command");
    d.keys("escape");
    d.view.read_with(d.win, |v, cx| {
        assert_eq!(v.input.read(cx).text(), "Conversation draft");
        assert_eq!(v.input.read(cx).selection(), (0, 2));
    });
}

#[gpui::test]
fn goal_status_search_from_threads_keeps_the_draft_behind_the_list(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("escape ctrl-l");
    result_inside_search(&mut d);
    focus_is(d.win, "Find work or a command");
    d.keys("escape");
    d.view
        .read_with(d.win, |v, cx| assert!(v.model.read(cx).agent.state().list_view()));
    d.keys("alt-left");
    d.view.read_with(d.win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert!(!agent.state().list_view());
        assert_eq!(agent.state().thread(), Some("t-1"));
        assert_eq!(agent.current_draft(), "Conversation draft");
    });
}

#[gpui::test]
fn goal_status_nested_visits_restore_each_selection_in_the_same_draft(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("escape home shift-right shift-right ctrl-shift-g");
    deliver_current(&mut d);
    d.keys("i");
    let AgentCommand::OpenGoalSource(outer) = command(&d.commands) else {
        panic!("open original instruction")
    };
    deliver(&d.view, d.win, history(outer.request, original()));
    d.win
        .update(|w, cx| w.focus(&d.view.read(cx).input.focus_handle(cx), cx));
    d.keys("home shift-right ctrl-shift-g");
    deliver_current(&mut d);
    d.keys("o");
    let AgentCommand::OpenGoalSource(inner) = command(&d.commands) else {
        panic!("open result")
    };
    return_from_result(&mut d, &inner);
    d.keys("escape");
    d.view
        .read_with(d.win, |v, cx| assert_eq!(v.input.read(cx).selection(), (0, 1)));
    open_hit(&mut d);
    back_to_hit(&mut d);
    assert!(has(d.win, Role::Button, "Back to where you left off"));
    d.keys("alt-left");
    let AgentCommand::OpenHistory { request, .. } = command(&d.commands) else {
        panic!("return to original goal")
    };
    deliver(&d.view, d.win, history(request, original()));
    deliver_current(&mut d);
    d.keys("escape");
    d.view.read_with(d.win, |v, cx| {
        assert_eq!(v.input.read(cx).text(), "Conversation draft");
        assert_eq!(v.input.read(cx).selection(), (0, 2));
    });
}

#[gpui::test]
fn goal_status_moving_search_to_a_window_preserves_the_goal_and_draft(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    deliver_event(&d.view, d.win, changed());
    deliver_current(&mut d);
    d.keys("i");
    let AgentCommand::OpenGoalSource(visit) = command(&d.commands) else {
        panic!("open original instruction")
    };
    deliver(&d.view, d.win, history(visit.request, original()));
    open_hit(&mut d);
    let model = d.win.update(|w, cx| {
        let model = d.view.read(cx).model.clone();
        model.update(cx, |m, _| m.agent_window = Some(w.window_handle()));
        model
    });
    d.keys("ctrl-o");
    d.win.executor().advance_clock(Duration::from_millis(60));
    d.win.run_until_parked();
    let window = model.read_with(d.win, |m, _| {
        assert!(m.drawer_place.popped);
        m.agent_window.unwrap()
    });
    let commands = d.commands;
    let mut win = VisualTestContext::from_window(window, cx);
    win.simulate_resize(size(px(980.), px(800.)));
    win.run_until_parked();
    let view = window
        .downcast::<AgentSurface>()
        .unwrap()
        .update(cx, |_, _, cx| cx.entity())
        .unwrap();
    let mut d = Drawer {
        view,
        win: &mut win,
        commands,
    };
    d.keys("alt-left");
    let AgentCommand::OpenHistory { request, .. } = command(&d.commands) else {
        panic!("return to the original message")
    };
    deliver(&d.view, d.win, history(request, original()));
    assert!(has(d.win, Role::Button, "Back to where you left off"));
    d.keys("alt-left");
    let AgentCommand::OpenHistory { request, .. } = command(&d.commands) else {
        panic!("return to the goal")
    };
    deliver(&d.view, d.win, history(request, original()));
    deliver_current(&mut d);
    focus_is(d.win, "Source · Message 2");
    d.keys("escape");
    d.view
        .read_with(d.win, |v, cx| assert_eq!(v.input.read(cx).text(), "Conversation draft"));
}

#[gpui::test]
fn goal_status_a_second_search_under_a_goal_keeps_both_returns(cx: &mut TestAppContext) {
    two_searches(cx, false);
}

#[gpui::test]
fn goal_status_a_goal_visit_between_searches_keeps_both_returns(cx: &mut TestAppContext) {
    two_searches(cx, true);
}

fn two_searches(cx: &mut TestAppContext, visit_between: bool) {
    let mut d = Drawer::open(cx);
    deliver_event(&d.view, d.win, changed());
    deliver_current(&mut d);
    d.keys("o");
    let AgentCommand::OpenGoalSource(visit) = command(&d.commands) else {
        panic!("open result")
    };
    deliver(&d.view, d.win, history(visit.request, original()));
    open_hit(&mut d);
    if visit_between {
        d.keys("ctrl-shift-g");
        deliver_current(&mut d);
        d.keys("o");
        let AgentCommand::OpenGoalSource(inner) = command(&d.commands) else {
            panic!("open inner result")
        };
        return_from_result(&mut d, &inner);
        d.keys("escape");
    }
    open_hit(&mut d);
    back_to_hit(&mut d);
    back_to_hit(&mut d);
    assert!(has(d.win, Role::Button, "Back to where you left off"));
    d.keys("alt-left");
    let AgentCommand::OpenHistory { request, .. } = command(&d.commands) else {
        panic!("return to goal")
    };
    deliver(&d.view, d.win, history(request, original()));
    deliver_current(&mut d);
    focus_is(d.win, "Result · Turn 1 · Revision 1");
}

#[gpui::test]
fn goal_status_back_keeps_the_draft_in_front_and_the_partial_answer_with_its_question(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("escape");
    let mut source = original();
    let mut question = request_source("t-1")["source"]["turns"][0].take();
    question["turn"] = json!(3);
    source["turns"].as_array_mut().unwrap().push(question);
    source["working"] = json!(true);
    source["project"] = json!("one");
    let link = json!({"thread":"t-1","turn":3,"request":"same"});
    deliver(
        &d.view,
        d.win,
        json!({"event":"threads","threads":[{
            "thread":"t-1","project":"one","conversation":true,"working":true,"waiting":true,"turns":3,
            "cwd":"/work/Books","pending":[{"link":link,"title":"Which part?"}]
        }]}),
    );
    let mut resumed = source.clone();
    resumed["reply"] = json!("resumed");
    deliver(&d.view, d.win, resumed);
    d.commands.try_iter().for_each(drop);
    d.keys("ctrl-shift-g");
    let AgentCommand::ProjectGoals(query) = command(&d.commands) else {
        panic!("read goals")
    };
    let mut page = current(&query, true);
    page["status"]["g-key"]["requests"] = json!([link]);
    deliver(&d.view, d.win, page.clone());
    d.keys("o");
    let AgentCommand::OpenGoalSource(visit) = command(&d.commands) else {
        panic!("visit question")
    };
    deliver(&d.view, d.win, history(visit.request, source.clone()));
    d.win.simulate_input("Chapter two");
    d.win.run_until_parked();
    let input = |d: &mut Drawer<'_>| d.view.read_with(d.win, |v, cx| v.input.read(cx).text().clone());
    assert_eq!(input(&mut d), "Chapter two");
    d.keys("alt-left");
    let AgentCommand::OpenHistory { request, .. } = command(&d.commands) else {
        panic!("return to goal")
    };
    deliver(&d.view, d.win, history(request, source.clone()));
    let AgentCommand::ProjectGoals(query) = command(&d.commands) else {
        panic!("reread goals")
    };
    page["request"] = json!(query.request);
    deliver(&d.view, d.win, page.clone());
    d.keys("escape");
    d.win.simulate_input(" here");
    d.win.run_until_parked();
    assert_eq!(input(&mut d), "Conversation draft here");
    d.keys("enter enter");
    assert_eq!(input(&mut d), "Chapter two");
    let collapsed = |d: &mut Drawer<'_>| {
        d.view.read_with(d.win, |v, cx| {
            v.model.read(cx).agent.pending_question().unwrap().collapsed
        })
    };
    d.intent(AgentIntent::AskToggleCollapsed);
    assert!(collapsed(&mut d));
    d.keys("ctrl-shift-g");
    let AgentCommand::ProjectGoals(query) = command(&d.commands) else {
        panic!("read goals")
    };
    page["request"] = json!(query.request);
    deliver(&d.view, d.win, page.clone());
    d.keys("o");
    let AgentCommand::OpenGoalSource(visit) = command(&d.commands) else {
        panic!("visit collapsed question")
    };
    deliver(&d.view, d.win, history(visit.request, source.clone()));
    assert!(!collapsed(&mut d));
    d.keys("alt-left");
    let AgentCommand::OpenHistory { request, .. } = command(&d.commands) else {
        panic!("back")
    };
    deliver(&d.view, d.win, history(request, source));
    let AgentCommand::ProjectGoals(query) = command(&d.commands) else {
        panic!("reread goals")
    };
    page["request"] = json!(query.request);
    deliver(&d.view, d.win, page);
    d.keys("escape");
    assert!(collapsed(&mut d));
    assert_eq!(input(&mut d), "Chapter two");
    d.no_save();
}

fn original() -> Value {
    json!({"thread":"t-1","cwd":"/work/Books","turns":[
        {"turn":1,"state":"done","message":"Read the map","answer":"Read.",
         "acts":[{"act":"a-one","kind":"command","title":"cargo test","state":"done","detail":"Result"}],
         "changes":{"files":1,"incomplete":false}},
        {"turn":2,"state":"done","message":ORIGINAL,"answer":"Ready."}
    ]})
}

fn history(request: u64, source: Value) -> Value {
    json!({"reply":"history-source","request":request,"source":source})
}

fn command(commands: &Receiver<AgentCommand>) -> AgentCommand {
    let mut found = commands.try_iter().filter(|command| {
        assert_read_only(command);
        assert!(
            !matches!(
                command,
                AgentCommand::Select { thread: Some(_) }
                    | AgentCommand::SelectConversation { .. }
                    | AgentCommand::LoadHistory(_)
                    | AgentCommand::FetchModes { .. }
                    | AgentCommand::FetchEfforts { .. }
                    | AgentCommand::FetchCommands { .. }
            ),
            "{command:?}"
        );
        matches!(
            command,
            AgentCommand::OpenGoalSource(_) | AgentCommand::OpenHistory { .. } | AgentCommand::ProjectGoals(_)
        )
    });
    let first = found.next().expect("one saved read");
    assert!(found.next().is_none());
    first
}

fn assert_read_only(command: &AgentCommand) {
    assert!(
        !matches!(
            command,
            AgentCommand::Send { .. }
                | AgentCommand::Retry { .. }
                | AgentCommand::SetModel { .. }
                | AgentCommand::SetMode { .. }
                | AgentCommand::SetEffort { .. }
                | AgentCommand::SetSwitch { .. }
                | AgentCommand::ChangeGoal(_)
        ),
        "{command:?}"
    );
}

fn deliver_current(d: &mut Drawer<'_>) {
    let AgentCommand::ProjectGoals(query) = command(&d.commands) else {
        panic!("expected goals")
    };
    deliver(&d.view, d.win, current(&query, false));
}

fn return_from_result(d: &mut Drawer<'_>, visit: &OpenGoalSource) {
    deliver(&d.view, d.win, history(visit.request, original()));
    assert!(has(d.win, Role::Button, "Back to where you left off"));
    d.keys("alt-left");
    let AgentCommand::OpenHistory { request, link } = command(&d.commands) else {
        panic!("expected return")
    };
    assert_eq!(link.thread, "t-1");
    assert_eq!(link.project.as_deref(), Some("one"));
    deliver(&d.view, d.win, history(request, original()));
    deliver_current(d);
    focus_is(d.win, "Result · Turn 1 · Revision 1");
}

#[gpui::test]
fn a_result_return_after_a_harness_change_keeps_the_new_target_and_the_unsent_draft(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    deliver(
        &d.view,
        d.win,
        json!({"event":"thread-updated","thread":"t-1",
        "instance":"first","session_instance":"first","harness_name":"First","mode":"ask-first"}),
    );
    deliver_event(&d.view, d.win, changed());
    let refresh = |d: &mut Drawer<'_>| {
        let AgentCommand::ProjectGoals(query) = command(&d.commands) else {
            panic!("expected goals")
        };
        let mut data = current(&query, false);
        data["status"]["g-map"]["result"] = json!({"thread":"t-1","turn":3,"revision":1,
            "state":"done","excerpt":"The map is ready."});
        data["goals"][0]["stop_when"] = json!("Wait for approval before printing");
        deliver(&d.view, d.win, data);
    };
    refresh(&mut d);
    d.keys("o");
    let AgentCommand::OpenGoalSource(visit) = command(&d.commands) else {
        panic!("expected result")
    };
    assert_eq!(visit.goal, "g-map");
    assert_eq!(visit.link.turn, 3);
    assert_eq!(visit.link.target, GoalDestination::Result { reply: true });
    let mut opened = original();
    opened["project"] = json!("one");
    opened["instance"] = json!("first");
    opened["session_instance"] = json!("first");
    opened["harness_name"] = json!("First");
    opened["mode"] = json!("ask-first");
    opened["turns"].as_array_mut().unwrap().push(json!({
        "turn":3,"state":"done","message":"Check the result","answer":"The map is ready."}));
    deliver(&d.view, d.win, history(visit.request, opened.clone()));
    assert!(has(d.win, Role::Button, "Back to where you left off"));
    d.view.read_with(d.win, |view, cx| {
        let state = view.model.read(cx).agent.state();
        assert_eq!(state.thread_instance(), Some("first"));
        assert_eq!(state.session_instance(), Some("first"));
        assert_eq!(state.mode(), Some("ask-first"));
        assert!(state.moves().is_empty());
    });
    let mut change = json!({"turn":4,"from_instance":"first","from_harness_name":"First",
        "to_instance":"next","to_harness_name":"Next","mode_changed_to":"read-only"});
    let mut moved = opened;
    moved["moves"] = json!([change]);
    moved["instance"] = json!("next");
    moved["session_instance"] = json!("next");
    moved["harness_name"] = json!("Next");
    moved["mode"] = json!("read-only");
    moved["turns"].as_array_mut().unwrap().push(json!({
        "turn":4,"state":"done","message":"Read the map key","answer":"Two trails."}));
    change["event"] = json!("thread-moved");
    change["thread"] = json!("t-1");
    deliver(&d.view, d.win, change);
    deliver(
        &d.view,
        d.win,
        json!({"event":"thread-updated","thread":"t-1","instance":"next",
            "session_instance":"next","harness_name":"Next","mode":"read-only"}),
    );
    d.keys("alt-left");
    let AgentCommand::OpenHistory { request, link } = command(&d.commands) else {
        panic!("expected return")
    };
    assert_eq!(link.thread, "t-1");
    assert_eq!(link.project.as_deref(), Some("one"));
    deliver(&d.view, d.win, history(request, moved));
    refresh(&mut d);
    focus_is(d.win, "Result · Turn 3 · Revision 1");
    d.view.read_with(d.win, |view, cx| {
        let goal = view.model.read(cx).agent.project().goals().unwrap().current().unwrap();
        assert_eq!(goal.goal, "g-map");
        assert_eq!(goal.revision, 1);
        assert_eq!(goal.stop_when.as_deref(), Some("Wait for approval before printing"));
    });
    d.keys("escape");
    let tree = crowbar_ui::capture_window_tree(d.win).unwrap();
    assert!(tree.nodes.iter().any(|(_, n)| {
        n.role() == Role::Splitter && n.label().is_some_and(|s| s.starts_with("Moved from First to Next"))
    }));
    d.win.simulate_input(" next");
    d.win.run_until_parked();
    d.view.read_with(d.win, |view, cx| {
        let agent = &view.model.read(cx).agent;
        assert_eq!(agent.state().thread(), Some("t-1"));
        assert_eq!(agent.state().thread_instance(), Some("next"));
        assert_eq!(agent.state().session_instance(), Some("next"));
        assert_eq!(agent.state().thread_harness_name(), Some("Next"));
        assert_eq!(agent.state().mode(), Some("read-only"));
        let [change] = agent.state().moves() else {
            panic!("expected a single move")
        };
        assert_eq!(change.turn, 4);
        assert_eq!(change.to_instance, "next");
        assert_eq!(agent.current_draft(), "Conversation draft next");
        assert_eq!(view.input.read(cx).text(), "Conversation draft next");
    });
    for command in d.commands.try_iter() {
        assert_read_only(&command);
    }
}

#[gpui::test]
fn goal_status_an_unavailable_assignment_keeps_its_receipt_without_a_dead_link(cx: &mut TestAppContext) {
    let d = Drawer::open(cx);
    deliver_event(&d.view, d.win, changed());
    let AgentCommand::ProjectGoals(query) = command(&d.commands) else {
        panic!("read goals")
    };
    let mut data = current(&query, false);
    data["goals"][0]["routes"] = json!([{"revision":1,"source_turn":2,"task":"k-1","destination":{"thread":"t-2","turn":3},
        "instance":"reviewer","mode":"read-only","state":"done","sent":true,"unavailable":true}]);
    deliver(&d.view, d.win, data);
    assert!(!has(d.win, Role::Link, "Open assignment 1 · Turn 3"));
    let tree = crowbar_ui::capture_window_tree(d.win).unwrap();
    assert!(tree.nodes.iter().any(|(_, n)| {
        n.role() == Role::Label
            && n.label()
                .is_some_and(|s| s.contains("Sent · reviewer") && s.contains("Unavailable"))
    }));
}

#[gpui::test]
fn goal_status_a_withdrawn_link_keeps_the_escape_key_and_the_next_draft_character(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    deliver_event(&d.view, d.win, changed());
    deliver_current(&mut d);
    d.keys("o");
    let AgentCommand::OpenGoalSource(visit) = command(&d.commands) else {
        panic!("expected result")
    };
    return_from_result(&mut d, &visit);
    deliver_event(&d.view, d.win, changed());
    let AgentCommand::ProjectGoals(query) = command(&d.commands) else {
        panic!("expected refresh")
    };
    let mut refreshed = current(&query, false);
    refreshed["status"]["g-map"] = json!({"kind":"waiting","next":"Wait for a message."});
    deliver(&d.view, d.win, refreshed);
    d.win.update(Window::simulate_next_frame);
    d.win.run_until_parked();
    assert!(!has(d.win, Role::Button, "Result · Turn 1 · Revision 1"));
    d.keys("escape");
    d.view
        .read_with(d.win, |view, cx| assert!(view.goals_panel(cx).is_none()));
    d.win.simulate_input(" next");
    d.win.run_until_parked();
    d.view.read_with(d.win, |view, cx| {
        assert_eq!(view.input.read(cx).text(), "Conversation draft next");
    });
}

#[gpui::test]
fn goal_status_keyboard_visit_back_restores_the_link_scroll_and_draft_and_a_late_link_stays_put(
    cx: &mut TestAppContext,
) {
    let mut d = Drawer::open(cx);
    deliver_event(&d.view, d.win, changed());
    deliver_current(&mut d);
    d.keys("o");
    let AgentCommand::OpenGoalSource(visit) = command(&d.commands) else {
        panic!("expected result")
    };
    assert_eq!(visit.goal, "g-map");
    assert_eq!(visit.link.turn, 1);
    assert_eq!(visit.link.target, GoalDestination::Result { reply: true });
    return_from_result(&mut d, &visit);
    let before = d.view.read_with(d.win, |view, _| {
        let scroll = view.project_review_scroll();
        let offset = -scroll.max_offset().y.min(px(36.));
        assert!(offset < px(0.));
        scroll.set_offset(gpui::point(px(0.), offset));
        offset
    });
    d.keys("enter");
    let AgentCommand::OpenGoalSource(again) = command(&d.commands) else {
        panic!("expected the focused result")
    };
    assert_eq!(visit.link, again.link);
    assert_ne!(visit.request, again.request);
    return_from_result(&mut d, &again);
    let after = d
        .view
        .read_with(d.win, |view, _| view.project_review_scroll().offset().y);
    assert!((after - before).abs() <= px(1.), "{before:?} -> {after:?}");
    d.keys("enter");
    let AgentCommand::OpenGoalSource(stale) = command(&d.commands) else {
        panic!("expected result")
    };
    deliver(&d.view, d.win, history(stale.request, Value::Null));
    deliver_current(&mut d);
    assert!(has(
        d.win,
        Role::Alert,
        "This link is no longer available. Check the current goal."
    ));
    d.keys("down");
    assert!(!has(
        d.win,
        Role::Alert,
        "This link is no longer available. Check the current goal."
    ));
    d.keys("up i");
    let AgentCommand::OpenGoalSource(source) = command(&d.commands) else {
        panic!("expected original message")
    };
    assert_eq!(source.link.target, GoalDestination::Source);
    assert_eq!(source.link.turn, 2);
    d.keys("down");
    deliver(&d.view, d.win, history(source.request, original()));
    d.view.read_with(d.win, |view, cx| {
        let panel = view.goals_panel(cx).unwrap();
        assert_eq!(panel.current().unwrap().goal, "g-key");
    });
    d.keys("escape");
    d.win.simulate_input(" here");
    d.win.run_until_parked();
    d.view.read_with(d.win, |view, cx| {
        assert_eq!(view.input.read(cx).text(), "Conversation draft here");
    });
}

fn follow(agent: &mut AgentController, link: GoalLink) -> Box<OpenGoalSource> {
    let target = agent.project().goals().unwrap().current().unwrap().into();
    let place = GoalPlace {
        target,
        history: false,
        link,
        version_group: None,
        offset: -72,
        selection: None,
    };
    let effects = act(agent, GoalAction::Follow(Box::new(place)));
    effects
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::OpenGoalSource(query)) => Some(query),
            _ => None,
        })
        .unwrap()
}

#[test]
fn goal_status_check_and_change_open_the_exact_saved_turn() {
    for target in [GoalDestination::Changes, GoalDestination::Check { id: "a-one".into() }] {
        let mut agent = conversation();
        let query = read(act(&mut agent, GoalAction::Open));
        agent.handle_event(parse_agent_event(&current(&query, false)).unwrap());
        let visit = follow(
            &mut agent,
            GoalLink {
                thread: "t-1".into(),
                turn: 1,
                target: target.clone(),
            },
        );
        let effects = agent.handle_event(parse_agent_event(&history(visit.request, original())).unwrap());
        let snapshot = agent.render_snapshot();
        assert!(snapshot.back_from_visit);
        if target == GoalDestination::Changes {
            assert_eq!(snapshot.changes.unwrap().turn, 1);
            assert!(
                effects
                    .iter()
                    .any(|effect| matches!(effect, AgentEffect::SendLeverCommand(
                AgentCommand::ReadChanges { thread, turn:1, file:None }) if thread == "t-1"))
            );
        } else {
            assert!(snapshot.expanded_acts.contains("a-one"));
            assert!(snapshot.opened_turns.contains(&1));
            assert_eq!(snapshot.goal_check.as_deref(), Some("a-one"));
        }
    }
}

#[test]
fn goal_status_a_live_request_opens_its_child_and_only_while_the_same_request_still_waits() {
    for waiting in [true, false] {
        let mut agent = conversation();
        let pending = json!({"thread":"t-task","turn":1,"request":"same"});
        let rows = json!({"event":"threads","threads":[
            {"thread":"t-1","project":"one","conversation":true,"title":"Map","cwd":"/work/Books","turns":2},
            {"thread":"t-task","project":"one","working":true,"waiting":true,"turns":1,
             "pending":[{"link":pending,"title":"Which part?"}],
             "parent":{"access":"parent","thread":"t-1","turn":2,"group":"check","task":"task-key"}}
        ]});
        agent.handle_event(parse_agent_event(&rows).unwrap());
        let query = read(act(&mut agent, GoalAction::Open));
        agent.handle_event(parse_agent_event(&current(&query, true)).unwrap());
        let request = serde_json::from_value(pending).unwrap();
        let visit = follow(&mut agent, GoalLink::for_request(&request));
        let mut source = request_source("t-task")["source"].take();
        if !waiting {
            source["turns"][0]["requests"] = json!([]);
        }
        agent.handle_event(parse_agent_event(&history(visit.request, source)).unwrap());
        if waiting {
            assert_eq!(agent.state().thread(), Some("t-task"));
            assert_eq!(agent.render_snapshot().pending_ask.unwrap().link, request);
            assert!(agent.project().goals().is_none());
        } else {
            assert_eq!(agent.state().thread(), Some("t-1"));
            assert!(agent.project().goals().unwrap().error.is_some());
        }
    }
}

#[gpui::test]
fn goal_status_on_a_narrow_drawer_keeps_links_in_reach_after_an_empty_read_and_long_titles(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    deliver_event(&d.view, d.win, changed());
    let AgentCommand::ProjectGoals(query) = command(&d.commands) else {
        panic!("expected goals")
    };
    let mut empty = page(&query, 1);
    empty["goals"] = json!([]);
    deliver(&d.view, d.win, empty);
    assert!(has(
        d.win,
        Role::Status,
        "No goals yet. Choose New goal to record a result from this turn."
    ));
    d.keys("o i end home");
    assert!(d.commands.try_iter().all(|c| c == AgentCommand::DrawerThread(None)));
    deliver_event(&d.view, d.win, changed());
    let AgentCommand::ProjectGoals(query) = command(&d.commands) else {
        panic!("expected goals")
    };
    deliver(&d.view, d.win, completed(&query, 0));
    let AgentCommand::ProjectGoals(next) = command(&d.commands) else {
        panic!("expected next page")
    };
    let mut latest = current(&next, false);
    let title = "Map key ".repeat(MAX_GOAL_BYTES / 8);
    latest["goals"][0]["text"] = json!(title);
    deliver(&d.view, d.win, latest);
    d.keys("end");
    d.view.read_with(d.win, |view, cx| {
        let panel = view.goals_panel(cx).unwrap();
        assert_eq!(panel.current().unwrap().goal, "g-old-31");
        assert_eq!(panel.rows.len(), 34);
    });
    d.keys("home");
    d.win.update(Window::simulate_next_frame);
    d.win.run_until_parked();
    d.view.read_with(d.win, |view, cx| {
        let panel = view.goals_panel(cx).unwrap();
        assert_eq!(panel.current().unwrap().text, title);
    });
    for id in ["goal-source:g-map:1", "goal-result:t-1:1"] {
        let bounds = control_bounds(&d.view, d.win, id).unwrap_or_else(|| panic!("{id} is outside the drawer"));
        assert!(
            bounds.left() >= px(0.)
                && bounds.right() <= px(360.)
                && bounds.top() >= px(0.)
                && bounds.bottom() <= px(720.),
            "{id} {bounds:?}"
        );
    }
    d.keys("i");
    let AgentCommand::OpenGoalSource(instruction) = command(&d.commands) else {
        panic!("expected instruction")
    };
    assert_eq!(instruction.link.target, GoalDestination::Source);
    assert_eq!(instruction.link.turn, 2);
    deliver(&d.view, d.win, history(instruction.request, original()));
    d.keys("alt-left");
    let AgentCommand::OpenHistory { request, .. } = command(&d.commands) else {
        panic!("expected return")
    };
    deliver(&d.view, d.win, history(request, original()));
    deliver_current(&mut d);
    focus_is(d.win, "Source · Message 2");
    d.keys("escape");
    d.win.simulate_input(" here");
    d.win.run_until_parked();
    d.view.read_with(d.win, |view, cx| {
        assert_eq!(view.input.read(cx).text(), "Conversation draft here");
    });
}

#[test]
fn goal_status_a_check_in_earlier_history_expands_after_its_exact_turn_arrives() {
    let mut agent = conversation();
    let query = read(act(&mut agent, GoalAction::Open));
    agent.handle_event(parse_agent_event(&current(&query, false)).unwrap());
    let target = GoalDestination::Check { id: "a-one".into() };
    let visit = follow(
        &mut agent,
        GoalLink {
            thread: "t-1".into(),
            turn: 1,
            target,
        },
    );
    let mut source = original();
    let first = source["turns"].as_array_mut().unwrap().remove(0);
    source["more"] = json!(true);
    let received = agent.handle_event(parse_agent_event(&history(visit.request, source)).unwrap());
    assert!(received.iter().any(|effect| matches!(effect,
        AgentEffect::SendLeverCommand(AgentCommand::EarlierTurns { thread, before: 2 }) if thread == "t-1")));
    assert!(!agent.render_snapshot().expanded_acts.contains("a-one"));
    let older = json!({"reply":"turns","thread":"t-1","turns":[first],"more":false});
    agent.handle_event(parse_agent_event(&older).unwrap());
    assert!(agent.render_snapshot().expanded_acts.contains("a-one"));
}

#[test]
fn goal_status_late_delivery_cannot_reopen_a_disappeared_check_or_a_closed_drawer() {
    for close in [false, true] {
        let mut agent = conversation();
        let query = read(act(&mut agent, GoalAction::Open));
        agent.handle_event(parse_agent_event(&current(&query, false)).unwrap());
        let target = GoalDestination::Check { id: "a-one".into() };
        let visit = follow(
            &mut agent,
            GoalLink {
                thread: "t-1".into(),
                turn: 1,
                target,
            },
        );
        if close {
            agent.handle_intent(AgentIntent::DrawerClosed);
            agent.handle_intent(AgentIntent::DrawerOpened);
        } else {
            let refresh = one_query(agent.handle_event(changed()));
            let mut fresh = current(&refresh, false);
            fresh["status"]["g-map"]["check"] = Value::Null;
            agent.handle_event(parse_agent_event(&fresh).unwrap());
        }
        agent.handle_event(parse_agent_event(&history(visit.request, original())).unwrap());
        assert!(!agent.render_snapshot().back_from_visit);
        assert!(!agent.render_snapshot().expanded_acts.contains("a-one"));
        if close {
            assert!(agent.project().goals().is_none());
        } else {
            assert!(agent.project().goals().unwrap().error.is_some());
        }
    }
}

#[test]
fn goal_status_desktop_asks_trigger_a_fresh_read_and_open_only_the_owning_turn() {
    let mut agent = loaded();
    let query = one_query(agent.handle_intent(AgentIntent::AsksWaiting(vec!["t-1".into()])));
    let mut page = current(&query, false);
    page["status"]["g-map"]["kind"] = json!("decision");
    page["status"]["g-map"]["desktop_asks"] = json!([{"thread":"t-1","turn":1,"id":"ra-one"}]);
    agent.handle_event(parse_agent_event(&page).unwrap());
    let ask = &agent.project().goals().unwrap().status["g-map"].desktop_asks[0];
    let link = GoalLink::for_desktop_ask(ask);
    let visit = follow(&mut agent, link);
    let effects = agent.handle_event(parse_agent_event(&history(visit.request, original())).unwrap());
    assert!(agent.render_snapshot().back_from_visit);
    assert!(agent.render_snapshot().pending_ask.is_none());
    assert!(!effects.iter().any(|effect| matches!(effect, AgentEffect::Root(_))));
}
