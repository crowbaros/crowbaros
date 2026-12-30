mod lifecycle;
mod settlement;

use super::*;
use crate::agent::controller::{FolderPicker, IntegrationChoice as Choice};
use crowbar_protocol::lever::{IntegrateCopies, IntegrationResult as View, IntegrationState};

fn commands(effects: Vec<AgentEffect>) -> impl Iterator<Item = AgentCommand> {
    effects.into_iter().filter_map(|effect| match effect {
        AgentEffect::SendLeverCommand(command) => Some(command),
        _ => None,
    })
}

fn pending_goal() -> (AgentController, GoalTarget, String) {
    let mut agent = conversation();
    let query = read(act(&mut agent, GoalAction::Open));
    let pending = agent.handle_event(parse_agent_event(&goal_page(&query)).unwrap());
    let key = expect_request(commands(pending), Action::Inspect { point: "i-map".into() });
    let target = GoalTarget::from(agent.project().goals().unwrap().current().unwrap());
    (agent, target, key)
}

fn open_review() -> (AgentController, String) {
    let (mut agent, target, inspection) = pending_goal();
    agent.handle_event(response(inspection, "inspection", true));
    let effects = act(
        &mut agent,
        GoalAction::Copies(target, GoalCopies::Result("i-map".into())),
    );
    let key = expect_request(commands(effects), Action::Review { point: "i-map".into() });
    (agent, key)
}

fn choose(agent: &mut AgentController, choice: Choice) -> Option<(String, Box<IntegrateCopies>)> {
    let effects = agent.handle_intent(AgentIntent::Action(ThreadAction::WorkFolder(FolderAction::Integrate(
        choice,
    ))));
    let mut calls = commands(effects).filter_map(|command| match command {
        AgentCommand::Integrate { key, request } => Some((key, request)),
        _ => None,
    });
    let next = calls.next();
    assert!(calls.next().is_none());
    next
}

fn check() -> Choice {
    Choice::Check {
        point: "i-map".into(),
        script: "map".into(),
        revision: "project".into(),
    }
}

fn recover() -> Choice {
    Choice::Recover {
        point: "i-map".into(),
        preview: "restore".into(),
    }
}

fn reply(key: String, view: Value, run: Option<Value>) -> AgentEvent {
    AgentEvent::CopiesChecked {
        key,
        result: Ok(CopyResponse::Integration {
            view: Box::new(serde_json::from_value(view).unwrap()),
            check: run.map(|run| Box::new(serde_json::from_value(run).unwrap())),
        }),
    }
}

fn review() -> Value {
    let AgentEvent::CopiesChecked {
        result: Ok(CopyResponse::Integration { view, .. }),
        ..
    } = response(String::new(), "review", true)
    else {
        unreachable!()
    };
    let mut result = serde_json::to_value(view).unwrap();
    result["checks"] = json!([{"id":"map","name":"Proof","command":"check"}]);
    result["recovery"]["digest"] = json!("restore");
    result
}

fn passed() -> Value {
    json!({"project":"one","run_id":"a-map","script_id":"map","name":"Proof","command":"check",
        "cwd":"/work/Books","setup":false,"status":"succeeded","exit_code":0,"elapsed_ms":4,"stdout":"","stderr":"",
        "stdout_truncated":false,"stderr_truncated":false,"stdout_omitted_bytes":0,"stderr_omitted_bytes":0})
}

fn reviewed() -> AgentController {
    let (mut agent, key) = open_review();
    agent.handle_event(reply(key, review(), None));
    let picker = picker(&agent);
    assert!(
        matches!(
            picker.integration.view.as_deref(),
            Some(View::Review { verified: true, .. })
        ),
        "{picker:?}"
    );
    assert!(!picker.integration.needs_review);
    agent
}

fn picker(agent: &AgentController) -> FolderPicker {
    agent
        .render_snapshot()
        .folder_picker
        .expect("the saved result should remain open")
}

fn changed() -> AgentEvent {
    parse_agent_event(&json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1"})).unwrap()
}

#[track_caller]
fn stale(agent: &mut AgentController) {
    let picker = picker(agent);
    assert!(
        picker.integration.needs_review,
        "A superseded result is still current: {picker:?}"
    );
    assert!(choose(agent, check()).is_none(), "An old command was offered");
    assert!(
        choose(agent, recover()).is_none(),
        "An old recovery preview was offered"
    );
}

#[test]
fn goal_integration_an_edit_during_the_first_read_supersedes_its_late_pass() {
    let (mut agent, key) = open_review();
    agent.handle_event(parse_agent_event(&json!({"event":"files-edited"})).unwrap());
    agent.handle_event(reply(key, review(), None));
    stale(&mut agent);
}

#[test]
fn goal_integration_an_edit_during_a_check_supersedes_its_late_pass() {
    let mut agent = reviewed();
    let (key, _) = choose(&mut agent, check()).unwrap();
    agent.handle_event(AgentEvent::FilesEdited(None));
    agent.handle_event(reply(key, review(), Some(passed())));
    stale(&mut agent);
}

#[test]
fn goal_integration_only_the_checks_own_updates_can_accompany_its_pass() {
    let activity = |id: &str| {
        parse_agent_event(&json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1","check_run":id}))
            .unwrap()
    };
    let mut agent = reviewed();
    let (key, _) = choose(&mut agent, check()).unwrap();
    agent.handle_event(activity("a-map"));
    agent.handle_event(reply(key, review(), Some(passed())));
    agent.handle_event(activity("a-map"));
    assert!(!picker(&agent).integration.needs_review);
    let (key, _) = choose(&mut agent, check()).unwrap();
    agent.handle_event(activity("a-other"));
    agent.handle_event(reply(key, review(), Some(passed())));
    stale(&mut agent);
}

#[test]
fn goal_integration_a_goal_edit_during_a_check_cannot_be_cleared_by_the_checks_own_updates() {
    let mut agent = reviewed();
    let (key, _) = choose(&mut agent, check()).unwrap();
    agent.handle_event(changed());
    agent.handle_event(
        parse_agent_event(
            &json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1","check_run":"a-map"}),
        )
        .unwrap(),
    );
    agent.handle_event(reply(key, review(), Some(passed())));
    stale(&mut agent);
}

#[test]
fn goal_integration_a_goal_change_during_a_review_supersedes_its_late_pass() {
    let mut agent = reviewed();
    let (key, _) = choose(&mut agent, Choice::Review("i-map".into())).unwrap();
    agent.handle_event(changed());
    agent.handle_event(reply(key, review(), None));
    stale(&mut agent);
}

#[test]
fn goal_integration_a_changed_command_invalidates_an_open_result() {
    let mut agent = reviewed();
    agent.handle_event(parse_agent_event(&projects()).unwrap());
    stale(&mut agent);
}

#[test]
fn goal_integration_an_idle_disconnect_cannot_leave_the_previous_pass_current() {
    let mut agent = reviewed();
    agent.handle_event(AgentEvent::Disconnected);
    if agent.render_snapshot().folder_picker.is_some() {
        stale(&mut agent);
    }
}

#[test]
fn goal_integration_reopening_a_retained_review_after_unreported_edits_needs_fresh_evidence() {
    let mut agent = reviewed();
    agent.handle_intent(AgentIntent::DrawerClosed);
    agent.handle_intent(AgentIntent::DrawerOpened);
    if agent.render_snapshot().folder_picker.is_some() {
        stale(&mut agent);
    }
}

#[test]
fn goal_integration_inconsistent_capacity_pages_cannot_restore_a_pending_inspection() {
    let (mut agent, _, key) = pending_goal();
    agent.handle_intent(AgentIntent::DraftChanged("Keep my draft".into()));
    let refresh = agent.handle_event(changed());
    let mut sent = commands(refresh);
    assert_eq!(sent.next(), Some(AgentCommand::CancelIntegration(key.clone())));
    let Some(AgentCommand::ProjectGoals(mut query)) = sent.next() else {
        panic!("expected a fresh listing")
    };
    assert_eq!(sent.next(), None);
    for retry in [false, true] {
        let mut first = goal_page(&query);
        first["next"] = json!(32);
        first["capacity"] = json!({"running":0,"waiting":1,"source":"default","tasks":[],"limit":2});
        first["goals"].as_array_mut().unwrap().pop();
        first["status"].as_object_mut().unwrap().remove("g-key");
        let next = read(agent.handle_event(parse_agent_event(&first).unwrap()));
        assert_eq!(next.after, Some(32));
        let mut end = goal_page(&next);
        end["goals"].as_array_mut().unwrap().remove(0);
        end["status"].as_object_mut().unwrap().remove("g-map");
        end["capacity"] = first["capacity"].clone();
        end["capacity"]["waiting"] = json!(0);
        let effects = agent.handle_event(parse_agent_event(&end).unwrap());
        if !retry {
            query = read(effects);
            assert_eq!(query.after, None);
        } else {
            assert_eq!(commands(effects).next(), None);
        }
    }
    assert!(agent.handle_event(response(key, "inspection", true)).is_empty());
    let view = agent.project().goals().unwrap();
    assert!(view.capacity.is_none() && view.current().is_none() && view.error.is_some());
    assert!(view.destination.is_none());
    assert_eq!(agent.current_draft(), "Keep my draft");
}

#[test]
fn goal_integration_switching_to_history_cancels_the_superseded_inspection() {
    let (mut agent, target, key) = pending_goal();
    let sent: Vec<_> = commands(act(&mut agent, GoalAction::History(target))).collect();
    assert!(sent.contains(&AgentCommand::CancelIntegration(key.clone())), "{sent:?}");
    assert!(
        sent.iter().any(
            |command| matches!(command, AgentCommand::ProjectGoals(query) if query.goal.as_deref() == Some("g-map"))
        )
    );
    assert!(agent.handle_event(response(key, "inspection", true)).is_empty());
    assert!(agent.project().goals().unwrap().destination.is_none());
}

fn refresh(agent: &mut AgentController, state: &str) {
    agent.handle_event(changed());
    stale(agent);
    let (key, request) = choose(agent, Choice::Review("i-map".into())).expect("Review again must be reachable");
    assert_eq!(request.action, Action::Review { point: "i-map".into() });
    assert!(
        request
            .goal
            .as_ref()
            .is_none_or(|work| work.goal == "g-map" && work.expected_revision == 2),
        "The old revision can no longer be used to fetch the new one: {request:?}"
    );
    let mut result = review();
    result["receipt"]["goal"]["current_revision"] = json!(2);
    result["receipt"]["goal"]["state"] = json!(state);
    result["receipt"]["goal"]["text"] = json!("Use the new map");
    result["verified"] = json!(false);
    if state == "stopped" {
        result["checks"] = json!([]);
    }
    agent.handle_event(reply(key, result, None));
    let picker = picker(agent);
    assert!(picker.error.is_none() && !picker.integration.needs_review, "{picker:?}");
    assert!(
        matches!(picker.integration.view.as_deref(), Some(View::Review { verified: false, receipt, .. })
        if receipt.goal.as_ref().is_some_and(|link| link.current_revision == 2)),
        "{picker:?}"
    );
}

#[test]
fn goal_integration_review_again_refreshes_instructions_before_the_person_can_run_another_check() {
    let mut agent = reviewed();
    refresh(&mut agent, "open");
    let (_, request) =
        choose(&mut agent, check()).expect("The person can request a check for the revision just reviewed");
    assert_eq!(
        request.goal,
        Some(GoalWork {
            goal: "g-map".into(),
            expected_revision: 2
        })
    );
}

#[test]
fn goal_integration_review_again_for_a_stopped_goal_still_offers_recovery_without_another_check() {
    let mut agent = reviewed();
    refresh(&mut agent, "stopped");
    assert!(choose(&mut agent, check()).is_none());
    let (_, request) = choose(&mut agent, recover()).expect("The person can still recover files after stopping");
    assert_eq!(
        request.goal,
        Some(GoalWork {
            goal: "g-map".into(),
            expected_revision: 2
        })
    );
}

#[test]
fn goal_integration_a_refused_check_keeps_the_diagnostic_and_recovery_point() {
    let mut agent = reviewed();
    let (key, _) = choose(&mut agent, check()).unwrap();
    let diagnostic = "The saved result no longer matches this folder. No command ran. Review the result again.";
    let mut failed = passed();
    failed["run_id"] = json!("a-refused");
    failed["status"] = json!("failed");
    failed["exit_code"] = Value::Null;
    failed["diagnostic"] = json!(diagnostic);
    let mut result = review();
    for field in ["current", "check_current", "verified"] {
        result[field] = json!(false);
    }
    result["checks"] = json!([]);
    agent.handle_event(reply(key, result, Some(failed)));
    let picker = picker(&agent);
    assert!(
        matches!(picker.integration.view.as_deref(), Some(View::Review { verified: false, receipt, .. })
        if receipt.point == "i-map"),
        "{picker:?}"
    );
    assert_eq!(
        picker
            .integration
            .check
            .as_ref()
            .and_then(|run| run.diagnostic.as_deref()),
        Some(diagnostic)
    );
    assert!(choose(&mut agent, check()).is_none());
    assert!(choose(&mut agent, recover()).is_some());
}

#[test]
fn goal_integration_a_recovery_receipt_survives_a_revision_saved_after_the_last_write() {
    let mut agent = reviewed();
    let (key, _) = choose(&mut agent, recover()).unwrap();
    agent.handle_event(changed());
    let mut receipt = review()["receipt"].clone();
    receipt["type"] = json!("receipt");
    receipt["state"] = json!("recovered");
    receipt["restored"] = json!(["map"]);
    receipt["goal"]["current_revision"] = json!(2);
    agent.handle_event(reply(key, receipt, None));
    let picker = picker(&agent);
    assert!(
        matches!(picker.integration.view.as_deref(), Some(View::Receipt(saved))
        if saved.point == "i-map" && saved.state == IntegrationState::Recovered),
        "{picker:?}"
    );
}

fn applying() -> (AgentController, String, Value) {
    let (mut agent, target, inspection) = pending_goal();
    agent.handle_event(response(inspection, "inspection", true));
    let effects = act(&mut agent, GoalAction::Copies(target, GoalCopies::Project));
    let (key, target) = commands(effects)
        .find_map(|command| match command {
            AgentCommand::ManageCopies { key, target, .. } => Some((key, target)),
            _ => None,
        })
        .unwrap();
    let mut receipt = review()["receipt"].clone();
    receipt["type"] = json!("receipt");
    receipt["check"] = Value::Null;
    let destination = &receipt["destination"];
    let source = json!({"copy":"c-map","thread":"t-copy","folder":{"path":"/copies/map","identity":"copy"},
        "start":"earlier","revision":"revision"});
    let change = json!({"id":"edit","path":"map","kind":"modified","line":1,"copy":"c-map","detail":"-A\n+B\n"});
    let copies = json!({"target":target,"discard":false,"copies":[{
        "copy":{"id":"c-map","project":"one","key":"a","start":"current","created_at":1,"files":1,"bytes":2,
            "exclusions":[],"source":destination,"working":source["folder"]},
        "used_by":{"thread":"t-copy","title":"Check the map"},"bytes":4096,
        "work":{"unique":{"edits":1,"paths":["map"],"commits":0,"revisions":[]}}
    }]});
    agent.handle_event(AgentEvent::CopiesChecked {
        key,
        result: Ok(CopyResponse::Review(serde_json::from_value(copies).unwrap())),
    });
    assert!(choose(&mut agent, Choice::Copy("c-map".into())).is_none());
    let (key, _) = choose(&mut agent, Choice::Compare).unwrap();
    let comparison = json!({"type":"compared","sources":[source],"changes":[change],"goal":receipt["goal"],
        "destination":destination,"other_acts":0,"incomplete":false});
    agent.handle_event(reply(key, comparison, None));
    assert!(choose(&mut agent, Choice::Keep("edit".into())).is_none());
    let (key, _) = choose(&mut agent, Choice::Preview).unwrap();
    let preview = json!({"type":"preview","files":[{"path":"map","changes":["edit"],"detail":"-A\n+B\n","unchanged":false}],
        "sources":[source],"goal":receipt["goal"],"destination":destination,"digest":"apply"});
    agent.handle_event(reply(key, preview, None));
    let (key, request) = choose(&mut agent, Choice::Apply("apply".into())).unwrap();
    assert_eq!(
        request.goal,
        Some(GoalWork {
            goal: "g-map".into(),
            expected_revision: 1
        })
    );
    receipt["sources"] = json!([source]);
    receipt["selected"] = json!([change]);
    (agent, key, receipt)
}

#[test]
fn goal_integration_an_apply_receipt_survives_a_revision_saved_after_the_last_write() {
    let (mut agent, key, mut receipt) = applying();
    receipt["goal"]["current_revision"] = json!(2);
    agent.handle_event(changed());
    agent.handle_event(reply(key, receipt, None));
    let picker = picker(&agent);
    assert!(
        matches!(picker.integration.view.as_deref(), Some(View::Receipt(saved))
        if saved.point == "i-map" && saved.state == IntegrationState::Applied &&
        saved.goal.as_ref().is_some_and(|goal| (goal.revision, goal.current_revision) == (1, 2))),
        "{picker:?}"
    );
    assert!(choose(&mut agent, Choice::Apply("apply".into())).is_none());
}

#[test]
fn goal_integration_an_apply_receipt_must_still_match_the_revision_the_person_selected() {
    let (mut agent, key, mut receipt) = applying();
    receipt["goal"]["revision"] = json!(2);
    receipt["goal"]["current_revision"] = json!(2);
    agent.handle_event(reply(key, receipt, None));
    let picker = picker(&agent);
    assert!(
        picker.error.is_some() && picker.integration.view.is_none(),
        "{picker:?}"
    );
}

#[test]
fn goal_integration_refresh_cannot_adopt_another_goals_point() {
    let mut agent = reviewed();
    agent.handle_event(changed());
    let (key, _) = choose(&mut agent, Choice::Review("i-map".into())).unwrap();
    let mut result = review();
    result["receipt"]["goal"]["goal"] = json!("g-key");
    agent.handle_event(reply(key, result, None));
    let picker = picker(&agent);
    assert!(picker.error.is_some(), "{picker:?}");
    assert!(choose(&mut agent, check()).is_none());
    assert!(choose(&mut agent, recover()).is_none());
}

#[gpui::test]
fn goal_integration_the_drawer_distinguishes_proposed_copies_from_the_applied_source(cx: &mut TestAppContext) {
    bind(cx);
    let model = drawer_test_model(cx);
    let (tx, commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent = conversation();
        m.agent_tx = Some(tx);
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 400., false, cx));
    win.simulate_resize(size(px(400.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_keystrokes("ctrl-shift-g");
    win.run_until_parked();
    let mut page = goal_page(&goals(&commands));
    page["status"]["g-map"]["tasks"] = json!([
        {"id":"k-used","group":"group","thread":"t-1","turn":2,"state":"done","copy":"c-used"},
        {"id":"k-early","group":"group","thread":"t-1","turn":2,"state":"done","copy":"c-early"},
        {"id":"k-part","group":"group","thread":"t-1","turn":2,"state":"done","copy":"c-part"},
        {"id":"k-left","group":"group","thread":"t-1","turn":2,"state":"done","copy":"c-left"},
        {"id":"k-new","group":"again","thread":"t-1","turn":2,"state":"done","copy":"c-unknown",
            "child":{"thread":"t-unknown","turn":2},"changed_files":1},
        {"id":"k-active","group":"now","thread":"t-1","turn":2,"state":"working","copy":"c-active"},
        {"id":"k-start","group":"now","thread":"t-1","turn":2,"state":"starting","copy":"c-start"},
        {"id":"k-empty","group":"now","thread":"t-1","turn":2,"state":"done","copy":"c-empty","changed_files":0}
    ]);
    page["status"]["g-map"]["more_tasks"] = json!(true);
    deliver(&view, win, page);
    let key = expect_request(commands.try_iter(), Action::Inspect { point: "i-map".into() });
    let mut inspection = review();
    inspection["type"] = json!("inspection");
    inspection["receipt"]["sources"] = json!([{"copy":"c-used","folder":{"path":"/copies/map","identity":"copy"},
        "start":"initial","task":"k-used","revision":"saved"}]);
    inspection["receipt"]["other_applications"] = json!({
        "c-early":"applied", "c-part":"interrupted", "c-hidden":"applied", "c-unknown":"applied"
    });
    inspection["receipt"]["other_application_tasks"] = json!({"c-early":"k-early","c-part":"k-part"});
    inspection["receipt"]["more_applications"] = json!(true);
    inspection["receipt"]["fully_selected_tasks"] = json!({"c-used":"k-used","c-early":"k-early","c-part":"k-part"});
    deliver_event(&view, win, reply(key, inspection, None));
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let labels: Vec<_> = tree.nodes.iter().filter_map(|(_, node)| node.label()).collect();
    let proposal = |id: &str| {
        labels.iter().any(|label| {
            label
                .lines()
                .any(|line| line.contains(id) && line.to_lowercase().contains("proposed"))
        })
    };
    assert!(
        labels.iter().any(|label| label.contains("Verified in project")),
        "{labels:?}"
    );
    assert!(proposal("c-left"), "The second copy still needs review: {labels:?}");
    assert!(proposal("c-unknown"), "{labels:?}");
    assert!(
        labels
            .iter()
            .any(|label| label.contains("Check project history for earlier selections")),
        "{labels:?}"
    );
    assert!(
        !proposal("c-active") && !proposal("c-start") && !proposal("c-empty"),
        "{labels:?}"
    );
    assert!(
        labels.iter().any(|label| label.contains("Check earlier copies")),
        "{labels:?}"
    );
    assert!(!proposal("c-used"), "{labels:?}");
    assert!(!proposal("c-early") && !proposal("c-part"), "{labels:?}");
    assert!(
        labels
            .iter()
            .any(|label| label.contains("Applied in another selection · copy c-early"))
    );
    assert!(
        labels
            .iter()
            .any(|label| label.contains("Interrupted selection · copy c-part"))
    );
    assert!(!labels.iter().any(|label| label.contains("c-hidden")));
}
