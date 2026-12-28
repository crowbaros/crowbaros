use super::*;

fn settled(key: String) -> AgentEvent {
    let mut answer = review();
    answer["review_id"] = json!("r-own");
    answer["receipt"]["check"] = Value::Null;
    answer["check_current"] = json!(false);
    answer["verified"] = json!(false);
    reply(key, answer, None)
}

fn file_notice(id: &str) -> AgentEvent {
    parse_agent_event(&json!({"event":"files-edited","review_id":id})).unwrap()
}

fn goal_notice(id: &str) -> AgentEvent {
    parse_agent_event(&json!({"event":"goals-changed","version":1,"project":"one",
        "thread":"t-1","review_id":id}))
    .unwrap()
}

fn deliver_review(order: [usize; 3], files: &str, goal: &str) -> AgentController {
    let (mut agent, key) = open_review();
    let mut events = [Some(settled(key)), Some(file_notice(files)), Some(goal_notice(goal))];
    for index in order {
        agent.handle_event(events[index].take().unwrap());
    }
    assert!(matches!(picker(&agent).integration.view.as_deref(),
        Some(View::Review { current: true, verified: false, receipt, .. })
        if receipt.point == "i-map" && receipt.state == IntegrationState::Applied));
    agent
}

const ORDERS: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];

#[test]
fn goal_integration_a_review_can_use_its_own_settlement_in_any_delivery_order() {
    let mut blocked = Vec::new();
    for order in ORDERS {
        let mut agent = deliver_review(order, "r-own", "r-own");
        if picker(&agent).integration.needs_review || choose(&mut agent, recover()).is_none() {
            blocked.push(order);
        }
    }
    assert!(
        blocked.is_empty(),
        "The review rejected its own file and goal updates: {blocked:?}"
    );
}

#[test]
fn goal_integration_another_clients_settlement_always_invalidates_the_review_of_the_same_point() {
    for order in ORDERS {
        for (files, goal) in [("r-other", "r-own"), ("r-own", "r-other"), ("r-other", "r-other")] {
            stale(&mut deliver_review(order, files, goal));
        }
    }
}

#[test]
fn goal_integration_an_untagged_change_cannot_be_cleared_by_a_settlement_reply_or_its_notices() {
    for unrelated in [changed(), AgentEvent::FilesEdited(None)] {
        let (mut agent, key) = open_review();
        agent.handle_event(file_notice("r-own"));
        agent.handle_event(unrelated);
        agent.handle_event(settled(key));
        agent.handle_event(goal_notice("r-own"));
        stale(&mut agent);
    }
}

#[test]
fn goal_integration_a_settlement_never_exempts_a_later_edit_or_a_second_review() {
    let mut agent = deliver_review([0, 1, 2], "r-own", "r-own");
    agent.handle_event(AgentEvent::FilesEdited(None));
    agent.handle_event(goal_notice("r-own"));
    stale(&mut agent);
    let (key, _) = choose(&mut agent, Choice::Review("i-map".into())).unwrap();
    agent.handle_event(file_notice("r-own"));
    agent.handle_event(reply(key, review(), None));
    stale(&mut agent);
}

#[test]
fn goal_integration_review_ids_cannot_stand_in_for_run_ids_or_ambiguous_notices() {
    for unrelated in [
        json!({"event":"files-edited","run_id":"r-own"}),
        json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1","check_run":"r-own"}),
        json!({"event":"files-edited","review_id":"r-own","run_id":"a-other"}),
        json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1",
            "review_id":"r-own","check_run":"a-other"}),
        json!({"event":"files-edited","review_id":""}),
    ] {
        for before in [true, false] {
            let (mut agent, key) = open_review();
            let notice = parse_agent_event(&unrelated).unwrap();
            let mut events = [notice, settled(key)];
            if !before {
                events.reverse();
            }
            for event in events {
                agent.handle_event(event);
            }
            stale(&mut agent);
        }
    }
    let mut agent = reviewed();
    let (key, _) = choose(&mut agent, check()).unwrap();
    agent.handle_event(file_notice("a-map"));
    agent.handle_event(reply(key, review(), Some(passed())));
    stale(&mut agent);
}
