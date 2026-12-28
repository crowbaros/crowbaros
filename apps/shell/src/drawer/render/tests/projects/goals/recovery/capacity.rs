use super::*;

fn refresh(drawer: &mut Drawer<'_>, capacity: Value) {
    refresh_with(drawer, capacity, |_| {});
}

fn refresh_with(drawer: &mut Drawer<'_>, capacity: Value, change: impl FnOnce(&mut Value)) {
    deliver(
        &drawer.view,
        drawer.win,
        json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1"}),
    );
    let query = drawer
        .commands
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::ProjectGoals(query) => Some(query),
            AgentCommand::ChangeGoal(_) => panic!("refresh saved a goal"),
            _ => None,
        })
        .expect("refresh goals");
    let mut snapshot = page(&query, 1);
    snapshot["capacity"] = capacity;
    snapshot["idle"] = json!(false);
    snapshot["status"] = json!({"g-map":{"kind":"waiting","next":"Check the tasks.","tasks":[
        {"id":"map","group":"draw","thread":"t-1","turn":1,"state":"starting",
            "purpose":"Check labels","waiting":"Old wait text"}
    ]}});
    snapshot["goals"][0]["stop_when"] = json!("Before printing");
    snapshot["goals"][0]["scope"] =
        json!({"groups":1,"queued":0,"working":0,"starting":1,"waits":0,"reports":0,"background":0});
    snapshot["goals"][1]["routes"] = json!([{
        "revision":1,"source_turn":2,"task":"key","instance":"reviewer","mode":"","state":"refused","sent":false
    }]);
    change(&mut snapshot);
    deliver(&drawer.view, drawer.win, snapshot);
    drawer.no_save();
}

#[gpui::test]
fn project_places_and_waits_refresh_around_the_selected_goal_and_preserve_the_draft(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    let mut capacity = json!({"running":1,"waiting":1,"limit":1,"source":"project","tasks":[
        {"parent":"t-2","task":"proof","purpose":"Check the index"},
        {"parent":"t-1","task":"map","purpose":"Check labels","goal":"g-map","revision":1,
         "position":1,"waiting_for":"Waiting for a place in this project. Limit of 1 delegate at once."}
    ]});
    refresh(&mut d, capacity.clone());
    assert!(has(
        d.win,
        Role::Status,
        "Project delegates · 1 running · 1 waiting\nLimit 1 · Project setting · Estimated cost unknown"
    ));
    assert!(has(
        d.win,
        Role::Status,
        "Check labels · Revision 1 · Waiting for a place in this project. Limit of 1 delegate at once. · Queue position 1"
    ));
    assert!(!has(d.win, Role::Label, "Old wait text"));
    let bounds = control_bounds(&d.view, d.win, "goal-capacity").unwrap();
    assert!(bounds.left() >= px(0.) && bounds.right() <= px(360.) && bounds.bottom() <= px(720.));
    d.keys("down");
    assert!(has(
        d.win,
        Role::Label,
        "Revision 1 · Refused · Nothing queued · reviewer"
    ));
    capacity["source"] = json!("default");
    capacity["limit"] = json!(2);
    capacity["tasks"][1]["waiting_for"] = json!("Unlock the keyring to go on.");
    capacity["tasks"][1].as_object_mut().unwrap().remove("position");
    refresh(&mut d, capacity);
    assert!(has(
        d.win,
        Role::Status,
        "Project delegates · 1 running · 1 waiting\nLimit 2 · Default in Lever Settings · Estimated cost unknown"
    ));
    assert!(has(
        d.win,
        Role::Label,
        "Revision 1 · Refused · Nothing queued · reviewer"
    ));
    d.keys("up");
    assert!(has(
        d.win,
        Role::Status,
        "Check labels · Revision 1 · Unlock the keyring to go on."
    ));
    d.keys("s");
    assert!(matches!(d.change(), GoalChange::Stop { goal, expected_revision: 1 } if goal == "g-map"));
    d.view.read_with(d.win, |view, cx| {
        let agent = &view.model.read(cx).agent;
        assert_eq!(agent.current_draft(), "Conversation draft");
        assert!(!agent.state().harness_started());
    });
}

#[test]
fn a_capacity_change_between_pages_retries_once_and_never_combines_the_two_queues() {
    for (settles, event) in [(true, false), (false, false), (true, true)] {
        let mut agent = conversation();
        let first = read(act(&mut agent, GoalAction::Open));
        let mut query = first;
        let last = if event { 2 } else { 1 };
        for attempt in 0..=last {
            assert!(query.after.is_none());
            let mut start = page(&query, 1);
            start["next"] = json!(32);
            start["capacity"] = json!({"running":0,"waiting":1,"source":"default","tasks":[],"limit":2});
            start["goals"].as_array_mut().unwrap().pop();
            let next = read(agent.handle_event(parse_agent_event(&start).unwrap()));
            assert_eq!(next.after, Some(32));
            let mut end = page(&next, 1);
            end["goals"].as_array_mut().unwrap().remove(0);
            end["capacity"] = start["capacity"].clone();
            if event && attempt == 1 {
                let change = json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1"});
                let sent = agent.handle_event(parse_agent_event(&change).unwrap());
                assert!(
                    !sent
                        .iter()
                        .any(|e| matches!(e, AgentEffect::SendLeverCommand(AgentCommand::ProjectGoals(_))))
                );
            }
            if !settles || attempt < last {
                end["capacity"]["waiting"] = json!(0);
            }
            let effects = agent.handle_event(parse_agent_event(&end).unwrap());
            if attempt < last {
                query = read(effects);
                continue;
            }
            assert!(
                !effects
                    .iter()
                    .any(|e| matches!(e, AgentEffect::SendLeverCommand(AgentCommand::ProjectGoals(_))))
            );
            let view = agent.project().goals().unwrap();
            if settles {
                assert_eq!(view.capacity.as_ref().unwrap().waiting, 1);
                assert_eq!(view.rows.len(), 2);
            } else {
                assert!(view.capacity.is_none() && view.current().is_none() && view.error.is_some());
            }
        }
    }
}

#[gpui::test]
fn a_yielded_assignment_keeps_the_reason_outside_the_link_in_a_narrow_drawer(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    let title = "Check the street labels and the footnotes for the old river crossing in the final chapter";
    let why = "Waiting for a project place to answer. Limit of 1 delegate at once.";
    let capacity = json!({"running":1,"waiting":1,"limit":1,"source":"project","tasks":[
        {"parent":"t-2","task":"other"},{"parent":"t-1","task":"map","goal":"g-map",
         "revision":1,"purpose":title,"waiting_for":why}]});
    refresh_with(&mut d, capacity, |snapshot| {
        let row = &mut snapshot["status"]["g-map"]["tasks"][0];
        row["purpose"] = json!(title);
        row["state"] = json!("working");
        row["child"] = json!({"thread":"t-child","turn":1});
    });
    assert!(has(d.win, Role::Status, &format!("Revision 1 · {why}")));
    assert!(has(d.win, Role::Link, title));
    assert!(!has(d.win, Role::Label, "Old wait text"));
}
