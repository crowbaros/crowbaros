use super::*;

fn finished_member(instance: &str, role: &str) -> (Working, Value) {
    finished_on(HarnessKind::ClaudeCode, FULL, instance, role)
}

fn finished_on(kind: HarnessKind, parent_mode: &str, instance: &str, role: &str) -> (Working, Value) {
    let mut work = asking::parent_on(kind, parent_mode);
    let assignment = asking::with(instance, &json!({"role":role}));
    let call = json!({"op":"delegate","thread":work.parent,"turn":1,"key":"start","assignments":[assignment]});
    let receipt = service_request(&mut work.pair, &call);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let task = &receipt["tasks"][0];
    let child = task["child"].as_str().unwrap().to_owned();
    work.child.clone_from(&child);
    groups::open_on(
        &mut work,
        &child,
        "review",
        task["mode"].as_str().unwrap(),
        assignment["model"].as_str().unwrap(),
    );
    work.prompt_in(&child, 1).unwrap();
    work.end(&child, 1);
    let listed = targets(&mut work.pair);
    let member = listed["saved"]["members"][0].clone();
    assert_eq!(member["child"], child, "{listed}");
    (work, member)
}

#[test]
fn a_system_experiment_leaves_the_previous_reviewer_available_to_return() {
    let (mut work, reviewer) = finished_on(HarnessKind::OpenCode, FULL, "opencode", "reviewer");
    experiments::install_copy_tools(&mut work.pair);
    let assignment = asking::with(
        "opencode",
        &json!({"role":"reviewer","access":"parent","workspace":{"type":"system_copy"}}),
    );
    let call = json!({"op":"delegate","thread":work.parent,"turn":1,"key":"try","assignments":[assignment]});
    let receipt = service_request(&mut work.pair, &call);
    let task = &receipt["tasks"][0];
    assert_eq!(task["system_copy"]["state"], "preparing", "{receipt}");
    let child = task["child"].as_str().unwrap();
    assert_ne!(child, reviewer["child"]);
    groups::open_on(
        &mut work,
        child,
        "try",
        asking::READS,
        assignment["model"].as_str().unwrap(),
    );
    work.prompt_in(child, 1).unwrap();
    work.end(child, 1);
    let listed = targets(&mut work.pair);
    assert_eq!(listed["saved"]["members"], json!([reviewer]), "{listed}");
}

fn send_again(work: &mut Working, member: &Value) -> Value {
    send_member(
        work,
        json!({
            "role":member["role"],"target":member["target"],"access":member["access"],
            "continue_child":member["child"],"mode":member["mode"]
        }),
    )
}

fn send_fresh(work: &mut Working, mode: &str) -> Value {
    send_member(
        work,
        json!({
            "role":"reviewer","target":{"instance":"fake","model":MODEL,"effort":"high"},
            "access":"parent","mode":mode
        }),
    )
}

fn send_member(work: &mut Working, member: Value) -> Value {
    send_choice(work, json!({"members":[member]}))
}

fn send_choice(work: &mut Working, choice: Value) -> Value {
    let pick = json!({"kind":"saved","choice":choice});
    let request = json!({"op":"send","thread":work.parent,"text":"Check again.","delegate":pick});
    let pair = &mut work.pair;
    pair.service
        .handle_request(PERSON, true, false, &request, &mut pair.log)
        .reply
        .unwrap_or_else(|| {
            catalog::project_replies(&mut pair.service, &mut pair.log, 1)
                .remove(0)
                .message
        })
}

fn check_unavailable(work: &mut Working, member: &Value) {
    let choices = targets(&mut work.pair);
    let sent = send_again(work, member);
    assert_eq!(
        (&choices["saved"]["members"], &sent["code"]),
        (&Value::Null, &json!("refused")),
        "{sent}"
    );
}

#[test]
fn a_cross_harness_reviewer_cannot_return_after_the_parent_switches_from_full_to_auto() {
    let (mut work, member) = finished_member("codex", "reviewer");
    asking::parent_reports(&mut work, HarnessKind::ClaudeCode, "auto");
    let again = asking::with("codex", &json!({"role":"reviewer","continue_child":work.child}));
    let call = call_for(&work.pair, "again", &[again]);
    refused(&work.pair.response(&call), "compare");
    check_unavailable(&mut work, &member);
}

#[test]
fn an_implementer_in_plan_cannot_return_even_when_the_parent_can_edit() {
    let (mut work, member) = finished_member("fake", "implementer");
    let mode = work.choose_mode(&work.child.clone(), "plan");
    assert_eq!(mode["reply"], "mode-set", "{mode}");
    let again = asking::with("fake", &json!({"role":"implementer","continue_child":work.child}));
    let call = call_for(&work.pair, "again", &[again]);
    refused(&work.pair.response(&call), "edit files");
    check_unavailable(&mut work, &member);
}

#[test]
fn a_reviewer_in_plan_returns_with_its_own_access_when_the_parent_can_edit() {
    let (mut work, _) = finished_member("fake", "reviewer");
    let mode = work.choose_mode(&work.child.clone(), "plan");
    assert_eq!(mode["reply"], "mode-set", "{mode}");
    let listed = targets(&mut work.pair);
    let member = &listed["saved"]["members"][0];
    assert_eq!(member["child"], work.child, "{member}");
    assert_eq!(member["mode"], "plan", "{member}");
}

#[test]
fn a_codex_child_cannot_return_when_review_settings_are_incompatible() {
    for (before, after) in [
        ("workspace-write+never", asking::WORKSPACE),
        (asking::WORKSPACE, "workspace-write+never"),
    ] {
        let (mut work, member) = finished_on(HarnessKind::Codex, before, "fake", "reviewer");
        asking::parent_reports(&mut work, HarnessKind::Codex, after);
        let again = asking::with("fake", &json!({"role":"reviewer","continue_child":work.child}));
        let call = call_for(&work.pair, "again", &[again]);
        refused(&work.pair.response(&call), "differ in when they ask the person");
        check_unavailable(&mut work, &member);
    }
}

#[test]
fn a_return_on_the_terminal_keeps_the_childs_access_when_the_parent_gains_more() {
    let (mut work, _) = finished_on(HarnessKind::ClaudeCode, "ask-first", "fake", "reviewer");
    asking::parent_reports(&mut work, HarnessKind::ClaudeCode, FULL);
    let listed = targets(&mut work.pair);
    let child = &listed["saved"]["members"][0]["child"];
    assert_eq!(child, &work.child);
    let mut again = asking::with(
        "fake",
        &json!({"role":"reviewer","continue_child":child,"access":"parent"}),
    );
    let call = |key: &str, item: &Value| json!({"op":"delegate", "thread":work.parent,"turn":1,"key":key,"assignments":[item]});
    let explicit = service_request(&mut work.pair, &call("explicit", &again));
    assert!(
        explicit["message"]
            .as_str()
            .is_some_and(|message| message.contains("less access")),
        "{explicit}"
    );
    again.as_object_mut().unwrap().remove("access");
    let ordinary = service_request(&mut work.pair, &call("ordinary", &again));
    assert_eq!(ordinary["tasks"][0]["mode"], "ask-first", "{ordinary}");
    assert_eq!(ordinary["tasks"][0]["child"], *child);
    assert_eq!(listed["saved"]["members"][0]["mode"], "ask-first");
}

#[test]
fn selecting_a_fresh_reviewer_in_plan_does_not_allow_full_access_at_send() {
    let mut work = asking::parent_on(HarnessKind::ClaudeCode, "plan");
    let offered_mode = |work: &mut Working| {
        let listed = targets(&mut work.pair);
        listed["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["instance"] == "fake")
            .unwrap()["mode"]
            .clone()
    };
    let selected = offered_mode(&mut work);
    assert_eq!(selected, "plan");
    asking::parent_reports(&mut work, HarnessKind::ClaudeCode, FULL);
    let current = offered_mode(&mut work);
    assert_eq!(current, FULL);
    let stale = send_fresh(&mut work, selected.as_str().unwrap());
    assert_eq!(stale["code"], "refused", "{stale}");
    assert!(stale["message"].as_str().unwrap().contains("access"), "{stale}");
    let sent = send_fresh(&mut work, current.as_str().unwrap());
    assert_eq!(sent["reply"], "queued", "{sent}");
}

#[test]
fn a_return_cannot_silently_gain_access_after_selection() {
    let (mut work, _) = finished_member("fake", "reviewer");
    let child = work.child.clone();
    assert_eq!(work.choose_mode(&child, "plan")["reply"], "mode-set");
    let prior = targets(&mut work.pair)["saved"]["members"][0].clone();
    assert_eq!(prior["child"], child);
    work.pair.harness.take_calls();
    assert_eq!(work.choose_mode(&child, FULL)["reply"], "mode-set");
    let next = targets(&mut work.pair)["saved"]["members"][0].clone();
    let stale = send_again(&mut work, &prior);
    assert_eq!(stale["code"], "refused", "{stale}");
    let sent = send_again(&mut work, &next);
    assert_eq!(sent["reply"], "queued", "{sent}");
}

fn refresh_catalog(pair: &mut Pair, model: &str, forbidden: &[&str], auto_unavailable: bool) {
    refresh_instance(pair, "fake", model, forbidden, auto_unavailable);
}

fn refresh_instance(pair: &mut Pair, instance: &str, model: &str, forbidden: &[&str], auto_unavailable: bool) {
    pair.harness.take_calls();
    let read = json!({"op":"models","instance":instance,"cwd":pair.project,"refresh":true});
    let requested = pair.service.handle_request(3, true, false, &read, &mut pair.log);
    assert!(requested.reply.is_none(), "{:?}", requested.reply);
    let answered = asking::answer_catalog(pair, model, forbidden, auto_unavailable);
    asking::until_told(pair, answered, 3);
}

#[test]
fn a_return_respects_the_harness_policy_for_the_childs_own_mode() {
    let (mut work, member) = finished_member("fake", "reviewer");
    let mode = work.choose_mode(&work.child.clone(), "plan");
    assert_eq!(mode["reply"], "mode-set", "{mode}");
    let pair = &mut work.pair;
    refresh_catalog(pair, MODEL, &["plan"], false);
    let again = asking::with("fake", &json!({"role":"reviewer","continue_child":work.child}));
    let call = call_for(pair, "again", &[again]);
    refused(&pair.response(&call), "own policy");
    check_unavailable(&mut work, &member);
}

#[test]
fn a_role_edited_to_require_changes_cannot_return_to_a_planning_child() {
    let (mut work, _) = finished_member("fake", "reviewer");
    let mode = work.choose_mode(&work.child.clone(), "plan");
    assert_eq!(mode["reply"], "mode-set", "{mode}");
    use_home(&mut work.pair);
    save(&mut work.pair, REVIEWER, "Requires: edits\n\nCorrect any errors.", None);
    let again = asking::with("fake", &json!({"role":"reviewer","continue_child":work.child}));
    let call = call_for(&work.pair, "again", &[again]);
    refused(&work.pair.response(&call), "edit files");
    let catalog = targets(&mut work.pair);
    let role = catalog["saved"]["roles"]["fake"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "reviewer")
        .unwrap();
    assert_eq!(role["requires"], "edits");
    assert!(catalog["saved"]["members"].is_null(), "{}", catalog["saved"]["members"]);
}

#[test]
fn a_reviewer_gaining_access_after_send_needs_confirmation_before_starting() {
    let (mut work, _) = finished_member("fake", "reviewer");
    let child = work.child.clone();
    let parent = work.parent.clone();
    assert_eq!(work.choose_mode(&child, "plan")["reply"], "mode-set");
    let picked = targets(&mut work.pair)["saved"]["members"][0].clone();
    let sent = send_again(&mut work, &picked);
    assert_eq!(sent["reply"], "queued", "{sent}");
    work.end(&parent, 1);
    let mut prompt = work.prompt_in(&parent, 2).unwrap();
    if !prompt.contains("<delegation-target>") {
        work.end(&parent, 2);
        prompt = work.prompt_in(&parent, 3).unwrap();
    }
    assert!(
        prompt.contains("<delegation-target>") && prompt.contains(&child),
        "{prompt}"
    );
    work.pair.harness.take_calls();
    assert_eq!(work.choose_mode(&child, FULL)["reply"], "mode-set");
    work.pair.selected(HarnessEvent::CatalogUpdated {
        thread_id: parent.clone(),
        catalog: Some(offered_models()),
        current_model: Some(MODEL.into()),
        current_mode: Some(FULL.into()),
        effort_changed: false,
    });
    let available = targets(&mut work.pair);
    let member = &available["saved"]["members"][0];
    assert_eq!(member["mode"], FULL, "{}", available["targets"][0]);
    let again = asking::with("fake", &json!({"role":"reviewer","continue_child":child}));
    decline_more_access(&mut work.pair, again);
    assert_eq!(
        work.text("SELECT CAST(count(*) AS TEXT) FROM tasks WHERE child_thread=?1", &child),
        "1"
    );
}

fn decline_more_access(pair: &mut Pair, assignment: Value) {
    let call = call_for(pair, "again", &[assignment]);
    let card = pair.request(&call);
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.contains("Plan") && detail.contains("Full access"), "{detail}");
    assert_eq!(pair.answer(&card, "no")["reply"], "ok");
    refused(&pair.next(), "declined");
}

#[test]
fn a_fresh_reviewer_gaining_access_after_send_needs_confirmation_before_starting() {
    let mut work = asking::parent_on(HarnessKind::ClaudeCode, "plan");
    let parent = work.parent.clone();
    let sent = send_fresh(&mut work, "plan");
    assert_eq!(sent["reply"], "queued", "{sent}");
    finish_turn(
        &mut work.pair.service,
        &work.pair.harness,
        &mut work.pair.log,
        &parent,
        1,
    );
    let prompt = work.prompt_in(&parent, 2).unwrap();
    assert!(prompt.contains("<delegation-target>"), "{prompt}");
    work.pair.harness.take_calls();
    asking::parent_reports(&mut work, HarnessKind::ClaudeCode, FULL);
    work.pair.selected(HarnessEvent::CatalogUpdated {
        thread_id: parent,
        catalog: Some(offered_models()),
        current_model: Some(MODEL.into()),
        current_mode: Some(FULL.into()),
        effort_changed: false,
    });
    decline_more_access(&mut work.pair, asking::with("fake", &json!({"role":"reviewer"})));
    assert_eq!(asking::tasks(&work.pair), 0);
}

fn reviewer_without_auto(start: &str, mode: &str, forbidden: &[&str]) -> (Working, Value) {
    let (mut work, mut prior) = finished_on(HarnessKind::ClaudeCode, start, "fake", "reviewer");
    let child = work.child.clone();
    if start != mode {
        assert_eq!(work.choose_mode(&child, mode)["reply"], "mode-set");
        prior["mode"] = json!(mode);
    }
    refresh_catalog(&mut work.pair, MODEL, forbidden, true);
    asking::parent_reports(&mut work, HarnessKind::ClaudeCode, "auto");
    (work, prior)
}

#[test]
fn the_bridge_lists_an_idle_reviewer_when_no_fresh_assignment_is_available() {
    let (mut work, prior) = reviewer_without_auto("auto", "plan", &[asking::READS]);
    let pair = &mut work.pair;
    let listed = targets(pair);
    assert_eq!(listed["saved"]["members"][0], prior, "{listed}");
    let query = tool(pair, "main", "delegate_targets", json!({"instance":"fake"}));
    let filtered = result(&pair.response(&query));
    assert_eq!(filtered["saved"]["members"][0], prior, "{filtered}");
    assert_eq!(filtered["capacity"], listed["capacity"]);
    assert_ne!(filtered["targets"][0]["status"], "available");
    assert_ne!(filtered["targets"][0]["read_only"]["status"], "available");
    let again = asking::with("fake", &json!({"role":"reviewer","continue_child":prior["child"]}));
    let request = json!({"op":"delegate","thread":work.parent,"turn":1,"key":"again","assignments":[again]});
    let receipt = service_request(pair, &request);
    assert_eq!(receipt["tasks"][0]["child"], prior["child"], "{receipt}");
    assert_eq!(receipt["tasks"][0]["mode"], "plan");
    let busy = result(&pair.response(&query));
    assert_eq!(busy["targets"], json!([]), "{busy}");
    assert!(busy.get("saved").is_none());
}

fn check_return_without_auto(start: &str, mode: &str) {
    let (mut work, prior) = reviewer_without_auto(start, mode, &[]);
    let child = work.child.clone();
    let listed = targets(&mut work.pair);
    let fresh = listed["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|target| target["instance"] == "fake")
        .unwrap();
    assert_eq!(fresh["detail"], crowbar_protocol::lever::MODEL_WITHOUT_AUTO, "{fresh}");
    let mut wrong = prior.clone();
    wrong["target"]["effort"] = json!("low");
    assert_eq!(send_again(&mut work, &wrong)["code"], "refused");
    assert_eq!(send_fresh(&mut work, mode)["code"], "refused");
    let sent = send_again(&mut work, &prior);
    let again = asking::with("fake", &json!({"role":"reviewer","continue_child":child}));
    let request = json!({"op":"delegate","thread":work.parent,"turn":1,"key":"again","assignments":[again]});
    let result = service_request(&mut work.pair, &request);
    assert_eq!(result["tasks"][0]["child"], child, "{result}");
    assert_eq!(result["tasks"][0]["mode"], mode, "{result}");
    assert_eq!(listed["saved"]["members"][0], prior, "{sent}");
    assert_eq!(sent["reply"], "queued", "{sent}");
}

#[test]
fn a_reviewer_in_plan_can_return_when_its_model_cannot_start_in_auto() {
    check_return_without_auto("auto", "plan");
}

#[test]
fn a_reviewer_in_ask_first_can_return_when_its_model_cannot_start_in_auto() {
    check_return_without_auto("ask-first", "ask-first");
}

#[test]
fn a_return_still_requires_the_model_in_the_project_catalogue() {
    let (mut work, member) = finished_member("fake", "reviewer");
    refresh_catalog(&mut work.pair, OTHER, &[], false);
    check_unavailable(&mut work, &member);
}

#[test]
fn a_partial_model_refusal_preserves_the_mode_of_the_original_choice() {
    let mut work = asking::parent_on(HarnessKind::ClaudeCode, "auto");
    let parent = work.parent.clone();
    let mut assignments = [
        asking::with("antigravity", &json!({"role":"researcher"})),
        asking::with("claude", &json!({"role":"reviewer"})),
    ];
    let members = assignments.each_ref().map(|a| {
        json!({
            "role":a["role"], "access":"parent", "mode":"auto",
            "target":{"instance":a["instance"],"model":a["model"],"effort":"high"}
        })
    });
    let sent = send_choice(&mut work, json!({"team":"second-look","members":members}));
    assert_eq!(sent["reply"], "queued", "{sent}");
    work.finishes(&parent, 1);
    work.prompt_in(&parent, 2).unwrap();
    let mut call = team_call(&work.pair, "second-look", "team", &assignments);
    call["arguments"]["report"] = json!("group");
    assert_eq!(work.pair.begin(&call), None);
    let first = work.auto_receipt("team");
    assert_eq!(first["tasks"].as_array().unwrap().len(), 2, "{first}");
    for (choice, task) in assignments.iter_mut().zip(first["tasks"].as_array().unwrap()) {
        choice["replaces_task"] = task["task"].clone();
        assert_eq!(task["mode"], "auto", "{first}");
        let child = task["child"].as_str().unwrap();
        work.prompt_in(child, 1).unwrap();
        work.pair.selected(HarnessEvent::PromptFinished {
            thread_id: child.into(),
            turn: 1,
            outcome: TurnOutcome::Failed("No result".into()),
        });
        work.rows_until(|work| work.task_of(child) == "failed");
    }
    work.finishes(&parent, 2);
    work.prompt_in(&parent, 3).unwrap();
    refresh_instance(&mut work.pair, "antigravity", "gemini-4-neon", &[], false);
    refresh_instance(&mut work.pair, "claude", OTHER, &[], false);
    let retry = call_for(&work.pair, "both", &assignments);
    assert_eq!(work.pair.begin(&retry), None);
    let partial = work.auto_receipt("both");
    assert_eq!(partial["tasks"][0]["mode"], "auto", "{partial}");
    assert!(partial["tasks"][1]["refusal"].is_string(), "{partial}");
    refresh_instance(&mut work.pair, "claude", "sonnet", &[], false);
    asking::parent_reports(&mut work, HarnessKind::ClaudeCode, FULL);
    let retry = call_for(&work.pair, "review", &assignments[1..]);
    let card = work.pair.request(&retry);
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.contains("Auto") && detail.contains("Full access"), "{detail}");
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    assert_eq!(asking::tasks(&work.pair), 4);
    asking::parent_reports(&mut work, HarnessKind::ClaudeCode, "auto");
    let retry = call_for(&work.pair, "same-mode", &assignments[1..]);
    assert_eq!(work.pair.begin(&retry), None);
    let started = work.auto_receipt("same-mode");
    assert_eq!(started["tasks"][0]["mode"], "auto", "{started}");
}

#[test]
fn a_role_refused_before_a_mode_was_chosen_needs_confirmation_to_start() {
    let mut work = asking::parent_on(HarnessKind::ClaudeCode, "plan");
    let requests = [assignment("researcher", MODEL), assignment("implementer", MODEL)];
    let call = json!({"op":"delegate","thread":work.parent,"turn":1,"key":"initial","assignments":requests});
    let first = service_request(&mut work.pair, &call);
    assert_eq!(first["tasks"][0]["mode"], "plan", "{first}");
    assert!(
        first["tasks"][1]["refusal"]
            .as_str()
            .is_some_and(|reason| reason.contains("edit files")),
        "{first}"
    );
    asking::parent_reports(&mut work, HarnessKind::ClaudeCode, FULL);
    let mut implementer = requests[1].clone();
    implementer["replaces_task"] = first["tasks"][1]["task"].clone();
    let retry = call_for(&work.pair, "work", &[implementer]);
    let card = work.pair.request(&retry);
    let detail = card["detail"].as_str().unwrap();
    assert!(
        detail.contains("implementer") && detail.contains("Full access"),
        "{detail}"
    );
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    assert_eq!(asking::tasks(&work.pair), 2);
}
