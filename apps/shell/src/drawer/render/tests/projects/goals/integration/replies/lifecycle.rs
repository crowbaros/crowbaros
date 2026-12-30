use super::*;
use crate::agent::transport::check_then_lose_review;
use crowbar_protocol::lever::ProjectScriptStatus;

fn completed_check(refusal: Option<&str>) {
    let mut agent = reviewed();
    let (key, request) = choose(&mut agent, check()).unwrap();
    let diagnostic = "The action was stopped. Check any files it wrote.";
    let mut run = passed();
    run["run_id"] = json!("a-stopped");
    run["status"] = json!("stopped");
    run["exit_code"] = Value::Null;
    run["diagnostic"] = json!(diagnostic);
    if refusal.is_some() {
        agent.handle_event(changed());
    }
    let result = check_then_lose_review(*request, serde_json::from_value(run).unwrap(), refusal);
    agent.handle_event(AgentEvent::CopiesChecked { key, result });
    let saved = picker(&agent);
    assert!(
        matches!(saved.integration.view.as_deref(), Some(View::Review { receipt, .. })
            if receipt.point == "i-map" && receipt.goal.as_ref().is_some_and(|goal| goal.goal == "g-map")),
        "A failed review lost the recovery point: {saved:?}"
    );
    assert!(
        saved
            .integration
            .check
            .as_ref()
            .is_some_and(|run| run.run_id == "a-stopped"
                && run.status == ProjectScriptStatus::Stopped
                && run.diagnostic.as_deref() == Some(diagnostic)),
        "{saved:?}"
    );
    assert!(!saved.busy());
    stale(&mut agent);
    let (key, next) = choose(&mut agent, Choice::Review("i-map".into())).unwrap();
    assert_eq!(next.action, Action::Review { point: "i-map".into() });
    assert!(next.goal.is_none(), "A retry must read current instructions: {next:?}");
    let mut fresh = review();
    fresh["receipt"]["goal"]["current_revision"] = json!(2);
    fresh["receipt"]["check"]["run"] = json!("a-stopped");
    fresh["receipt"]["check"]["status"] = json!("stopped");
    fresh["receipt"]["check"]["exit_code"] = Value::Null;
    fresh["verified"] = json!(false);
    agent.handle_event(reply(key, fresh, None));
    let reopened = picker(&agent);
    assert!(
        !reopened.integration.needs_review && reopened.error.is_none(),
        "{reopened:?}"
    );
    assert!(
        matches!(reopened.integration.view.as_deref(), Some(View::Review { verified: false, receipt, .. })
        if receipt.point == "i-map" && receipt.goal.as_ref().is_some_and(|goal| goal.current_revision == 2))
    );
}

#[test]
fn goal_integration_a_refused_follow_up_review_keeps_the_completed_check_and_point() {
    completed_check(Some(
        "Check the goal’s current instructions and review the saved result again.",
    ));
}

#[test]
fn goal_integration_a_lost_follow_up_review_keeps_the_completed_check_and_point() {
    completed_check(None);
}

fn closed(mut agent: AgentController, key: String, effects: Vec<AgentEffect>) {
    let sent: Vec<_> = commands(effects).collect();
    assert!(agent.project().goals().is_none());
    assert_eq!(
        sent.iter()
            .filter(|command| matches!(command, AgentCommand::CancelIntegration(id) if id == &key))
            .count(),
        1,
        "The closing panel left an inspection running: {sent:?}"
    );
    assert!(agent.handle_event(response(key, "inspection", true)).is_empty());
}

#[test]
fn goal_integration_dismissing_the_panel_or_opening_the_review_cancels_its_inspection() {
    for intent in [AgentIntent::Dismiss, AgentIntent::DrawerClosed] {
        let (mut agent, _, key) = pending_goal();
        let effects = agent.handle_intent(intent);
        closed(agent, key, effects);
    }
    let (mut agent, target, key) = pending_goal();
    let effects = act(
        &mut agent,
        GoalAction::Copies(target, GoalCopies::Result("i-map".into())),
    );
    assert!(effects.iter().any(|effect| matches!(effect,
        AgentEffect::SendLeverCommand(AgentCommand::Integrate { request, .. })
            if matches!(request.action, Action::Review { .. }))));
    closed(agent, key, effects);
}

#[test]
fn goal_integration_losing_the_project_cancels_the_inspection_when_the_panel_closes() {
    let (mut agent, _, key) = pending_goal();
    let effects = agent.handle_event(parse_agent_event(&json!({"event":"projects","projects":[]})).unwrap());
    closed(agent, key, effects);
}

#[test]
fn goal_alternatives_the_receipt_keeps_each_chosen_file_version_beside_its_copy_after_the_tasks_leave_view() {
    let (mut agent, _, key) = pending_goal();
    let mut inspection = review();
    inspection["type"] = json!("inspection");
    let sources = ["opening", "ending"].map(|name| {
        json!({
            "copy":name, "folder":{"path":format!("/copies/{name}"),"identity":name},
            "thread":name,"task":name,"start":"initial","revision":format!("comparison-{name}"),
            "version":{"group":"maps","task":name,"basis":"common","decision":2,
                "chosen":{"goal_revision":1,"turn":2,"outcome":"done","revision":format!("edit-{name}"),"at":1}}
        })
    });
    inspection["receipt"]["sources"] = json!(sources);
    agent.handle_event(reply(key, inspection, None));
    let status = agent.project().goals().unwrap().destination.as_deref().unwrap();
    for name in ["opening", "ending"] {
        let source = format!("From copy {name}\nChoice 2 · turn 2 · Version edit-{name}");
        assert!(status.contains(&source), "{status}");
    }
}

fn continued_status(applied: &str, earlier: Option<&str>) -> String {
    let mut agent = conversation();
    let query = read(act(&mut agent, GoalAction::Open));
    let mut page = goal_page(&query);
    page["status"]["g-map"]["tasks"] = json!([
        {"id":"k-next","group":"again","thread":"t-1","turn":2,"state":"done","copy":"c-map",
            "child":{"thread":"t-copy","turn":2}},
        {"id":"k-left-2","group":"again","thread":"t-1","turn":2,"state":"done","copy":"c-left",
            "child":{"thread":"t-left","turn":2}},
        {"id":"k-first","group":"first","thread":"t-1","turn":2,"state":"done","copy":"c-map",
            "child":{"thread":"t-copy","turn":1}},
        {"id":"k-left-1","group":"first","thread":"t-1","turn":2,"state":"done","copy":"c-left",
            "child":{"thread":"t-left","turn":1}}
    ]);
    let effects = agent.handle_event(parse_agent_event(&page).unwrap());
    let key = expect_request(commands(effects), Action::Inspect { point: "i-map".into() });
    let mut inspection = review();
    inspection["type"] = json!("inspection");
    inspection["receipt"]["sources"] = json!([{"copy":"c-map","folder":{"path":"/copies/map","identity":"copy"},
        "start":"initial","task":applied,"thread":"t-copy","revision":"saved"}]);
    inspection["receipt"]["fully_selected_tasks"] = json!({"c-map":applied});
    if let Some(task) = earlier {
        inspection["receipt"]["other_applications"] = json!({"c-left":"applied"});
        inspection["receipt"]["other_application_tasks"] = json!({"c-left":task});
        inspection["receipt"]["fully_selected_tasks"]["c-left"] = json!(task);
    }
    agent.handle_event(reply(key, inspection, None));
    let status = agent.project().goals().unwrap().destination.as_deref().unwrap();
    assert!(
        status.contains("Verified in project") && status.contains("From copy c-map"),
        "{status}"
    );
    assert_eq!(
        status.matches("Proposed in copy c-left").count(),
        usize::from(earlier != Some("k-left-2")),
        "{status}"
    );
    status.to_owned()
}

#[test]
fn goal_integration_the_drawer_shows_a_newer_proposal_alongside_a_verified_selection() {
    let status = continued_status("k-first", None);
    assert_eq!(status.matches("Proposed in copy c-map").count(), 1, "{status}");
}

#[test]
fn goal_integration_the_drawer_lists_each_proposal_once_and_omits_already_applied_tasks() {
    let status = continued_status("k-next", None);
    assert!(!status.contains("Proposed in copy c-map"), "{status}");
}

#[test]
fn goal_integration_the_drawer_distinguishes_later_proposals_in_either_of_two_applied_copies() {
    for (applied, earlier, pending) in [("k-next", "k-left-1", "c-left"), ("k-first", "k-left-2", "c-map")] {
        let status = continued_status(applied, Some(earlier));
        assert!(
            status.contains("Applied in another selection · copy c-left"),
            "{status}"
        );
        assert_eq!(status.matches("Proposed in copy").count(), 1, "{status}");
        assert!(status.contains(&format!("Proposed in copy {pending}")), "{status}");
    }
}

#[test]
fn goal_integration_a_completed_command_spares_only_its_own_check_in_the_drawer() {
    let finished = |id: &str| parse_agent_event(&json!({"event":"files-edited","run_id":id})).unwrap();
    let mut agent = reviewed();
    let (key, _) = choose(&mut agent, check()).unwrap();
    agent.handle_event(finished("a-map"));
    agent.handle_event(reply(key, review(), Some(passed())));
    agent.handle_event(finished("a-map"));
    assert!(!picker(&agent).integration.needs_review);
    agent.handle_event(finished("a-other"));
    stale(&mut agent);
    let mut agent = reviewed();
    let (key, _) = choose(&mut agent, check()).unwrap();
    agent.handle_event(finished("a-other"));
    agent.handle_event(reply(key, review(), Some(passed())));
    stale(&mut agent);
}

#[test]
fn goal_integration_revisiting_a_recovered_or_unchanged_receipt_keeps_the_copy_proposed() {
    for (state, outcome) in [("recovered", "Recovered"), ("unchanged", "No files changed")] {
        let mut agent = conversation();
        let query = read(act(&mut agent, GoalAction::Open));
        let mut page = goal_page(&query);
        page["status"]["g-map"]["tasks"] = json!([
            {"id":"k-map","group":"group","thread":"t-1","turn":2,"state":"done","copy":"c-map"}
        ]);
        let effects = agent.handle_event(parse_agent_event(&page).unwrap());
        let key = expect_request(commands(effects), Action::Inspect { point: "i-map".into() });
        let mut inspection = review();
        inspection["type"] = json!("inspection");
        for field in ["current", "check_current", "verified"] {
            inspection[field] = json!(false);
        }
        let receipt = &mut inspection["receipt"];
        receipt["sources"] = json!([{"copy":"c-map","folder":{"path":"/copies/map","identity":"copy"},
            "start":"initial","task":"k-map","revision":"saved"}]);
        receipt["state"] = json!(state);
        if state == "recovered" {
            receipt["restored"] = json!(["map"]);
        } else {
            receipt["written"] = json!([]);
            receipt["check"] = Value::Null;
        }
        agent.handle_event(reply(key, inspection, None));
        let status = agent.project().goals().unwrap().destination.as_deref().unwrap();
        assert!(
            status.contains(outcome) && !status.contains("Verified in project"),
            "{status}"
        );
        assert!(
            status
                .lines()
                .any(|line| line.contains("c-map") && line.to_lowercase().contains("proposed")),
            "This result left the edits in the copy: {status}"
        );
    }
}
