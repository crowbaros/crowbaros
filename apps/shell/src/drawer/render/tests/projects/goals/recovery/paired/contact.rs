use super::*;

#[test]
fn the_tasks_drawer_never_offers_to_send_a_linked_brief_as_a_receipt_check() {
    use crate::drawer::render::tasks::paired_task_note;
    use crowbar_protocol::lever::TaskSummary;

    for (state, unconfirmed, known_child, advice) in [
        (
            "unsent",
            true,
            false,
            "Check with fleet receipt · retrying may start work",
        ),
        ("working", true, true, "Check with fleet receipt"),
        ("unsent", false, false, "Open the goal to review this task"),
        ("stopping", true, true, "Send or check Stop with fleet sync"),
    ] {
        let task: TaskSummary = serde_json::from_value(json!({
            "id":"review","group":"checks","turn":1,"position":0,"access":"files-only",
            "instance":"reader","model":"fixture","started":1,"state":"working",
            "fleet":{"direction":"outgoing","machine":link().destination.pair.peer,"thread":"offered",
                "goal":{"project":"one","goal":"g-map","revision":1,"place":link().place},
                "state":state,"unconfirmed":unconfirmed,"child":known_child.then(||json!({"thread":"t-2","turn":1}))}
        }))
        .unwrap();
        assert_eq!(
            paired_task_note(&task).unwrap(),
            format!("On Writer · Writer · {advice}")
        );
    }
}

fn inspect(d: &mut Drawer<'_>) -> u64 {
    d.keys("l");
    let (serial, _, None) = next(d) else { panic!() };
    deliver_event(
        &d.view,
        d.win,
        response(serial, Ok(PairedGoalAnswer::Links(vec![link()]))),
    );
    d.click("goal-machine:pair");
    d.win.simulate_input("127.0.0.1:4567");
    d.keys("enter");
    let (serial, _, None) = next(d) else { panic!() };
    serial
}

#[gpui::test]
fn retry_after_a_failed_inspection_uses_the_address_the_person_sees(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    let serial = inspect(&mut d);
    d.keys("backspace");
    d.win.simulate_input("8");
    d.win.run_until_parked();
    deliver_event(&d.view, d.win, response(serial, Err("Check the address.".into())));
    let displayed = d
        .view
        .read_with(d.win, |view, cx| view.project_search.read(cx).text().to_owned());
    assert!(
        matches!(displayed.as_str(), "127.0.0.1:4567" | "127.0.0.1:4568"),
        "{displayed}"
    );
    d.keys("enter");
    let (_, Request::GoalTask { operation }, None) = next(&d) else {
        panic!()
    };
    let LinkedGoalTask::Targets { address, .. } = *operation else {
        panic!()
    };
    assert_eq!(address.to_string(), displayed);
}

#[gpui::test]
fn a_fifty_kibibyte_paste_cannot_replace_or_send_the_existing_paired_brief(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    let serial = inspect(&mut d);
    deliver_event(&d.view, d.win, response(serial, Ok(offer())));
    d.click("goal-harness:0");
    d.win.simulate_input("Read the index");
    d.keys("ctrl-a");
    d.win
        .update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("é".repeat(25 * 1024))));
    d.keys("ctrl-v");
    let field = d.view.read_with(d.win, |v, _| v.goal_form().brief.clone());
    let (bytes, error) = field.read_with(d.win, |field, _| (field.text().len(), field.unresolved_paste()));
    assert_eq!(bytes, "Read the index".len());
    assert_eq!(error, Some(crate::agent::controller::PasteFailure::TooLong));
    d.keys("ctrl-enter");
    assert!(
        d.commands
            .try_iter()
            .all(|cmd| !matches!(cmd, AgentCommand::PairedGoal { .. }))
    );
}

fn uncertain_start(d: &mut Drawer<'_>, unlinked: bool) -> Value {
    saved_start(d, unlinked, true)
}

fn saved_start(d: &mut Drawer<'_>, unlinked: bool, contacted: bool) -> Value {
    let mut data = pending_stop(d);
    let goal = &mut data["goals"][0];
    goal["revision"] = json!(1);
    goal["state"] = json!("open");
    goal["change"] = json!("add");
    goal["pending_stops"] = json!([]);
    let status = &mut data["status"]["g-map"];
    status["kind"] = json!("waiting");
    let paired = &mut status["tasks"][0]["paired"];
    paired["unlinked"] = json!(unlinked);
    paired["view"]["unconfirmed"] = json!(contacted);
    paired["view"]["state"] = json!("unsent");
    paired["view"].as_object_mut().unwrap().remove("child");
    deliver(&d.view, d.win, data.clone());
    let label = if contacted { "Reconnect" } else { "Send saved task" };
    tab_to(d, "goal-reconnect:remote", label);
    d.keys("enter");
    data
}

#[gpui::test]
fn the_enter_hint_names_the_first_delivery_of_an_unsent_assignment(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    saved_start(&mut d, false, false);
    assert!(has(d.win, Role::Button, "Send saved task"));
    assert!(has(d.win, Role::Label, "Enter send · Esc back"));
    d.win.simulate_input("127.0.0.1:4567");
    d.keys("enter");
    let (_, Request::GoalTask { operation }, None) = next(&d) else {
        panic!()
    };
    assert!(matches!(*operation, LinkedGoalTask::Sync { task, .. } if task == "remote"));
}

#[gpui::test]
fn enter_checks_an_uncertain_delivery_even_when_the_link_is_current(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    uncertain_start(&mut d, false);
    d.win.simulate_input("127.0.0.1:4567");
    d.keys("enter");
    let (_, Request::GoalTask { operation }, None) = next(&d) else {
        panic!()
    };
    assert!(
        matches!(operation.as_ref(), LinkedGoalTask::Status { task, .. } if task == "remote"),
        "{operation:?}"
    );
}

#[gpui::test]
fn only_an_explicit_retry_may_start_a_saved_assignment_after_an_uncertain_delivery(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    uncertain_start(&mut d, false);
    assert!(has(d.win, Role::Button, "Check assignment"));
    assert!(has(d.win, Role::Button, "Retry contact"));
    d.win.simulate_input("127.0.0.1:4567");
    tab_to(&mut d, "goal-retry-contact", "Retry contact");
    d.keys("enter");
    let (_, Request::GoalTask { operation }, None) = next(&d) else {
        panic!()
    };
    assert!(matches!(*operation, LinkedGoalTask::Sync { task, .. } if task == "remote"));
}

#[gpui::test]
fn removing_the_link_while_the_address_is_open_retires_retry_but_keeps_the_receipt_check(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    let mut data = uncertain_start(&mut d, false);
    data["request"] = pending_stop(&mut d)["request"].clone();
    data["status"]["g-map"]["tasks"][0]["paired"]["unlinked"] = json!(true);
    deliver(&d.view, d.win, data);
    assert!(!has(d.win, Role::Button, "Retry contact"));
    assert!(has(d.win, Role::Button, "Check assignment"));
}

#[gpui::test]
fn a_missing_link_can_only_check_an_uncertain_start_and_never_offers_to_send_it(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    let mut data = uncertain_start(&mut d, true);
    assert!(has(d.win, Role::Button, "Check assignment"));
    assert!(!has(d.win, Role::Button, "Retry contact"));

    data["request"] = pending_stop(&mut d)["request"].clone();
    data["status"]["g-map"]["tasks"][0]["paired"]
        .as_object_mut()
        .unwrap()
        .remove("unlinked");
    deliver(&d.view, d.win, data);
    assert!(has(d.win, Role::Button, "Check assignment"));
    d.win.simulate_input("127.0.0.1:4567");
    d.keys("enter");
    let (_, Request::GoalTask { operation }, None) = next(&d) else {
        panic!()
    };
    assert_eq!(serde_json::to_value(operation).unwrap()["kind"], "status");
}

fn independent_receipt(cx: &mut TestAppContext, state: &str, label: &str) {
    let mut d = Drawer::open(cx);
    let mut data = pending_stop(&mut d);
    data["goals"][0]["pending_stops"] = json!([]);
    let task = &mut data["status"]["g-map"]["tasks"][0];
    task["state"] = json!(state);
    let paired = &mut task["paired"];
    let view = &mut paired["view"];
    view["state"] = json!(state);
    view["independent"] = json!(true);
    view["unconfirmed"] = json!(false);
    if state == "done" {
        view["check"] = json!("finished");
        paired["excerpt"] = json!("Read the findings");
    }
    deliver(&d.view, d.win, data);
    assert!(has(
        d.win,
        Role::Status,
        &format!("On Writer · Writer · Independent · {label}")
    ));
    for action in ["Follow up Stop", "Reconnect", "Retry contact", "Send saved task"] {
        assert!(!has(d.win, Role::Button, action), "{action}");
    }
    if state == "working" {
        assert!(has(d.win, Role::Button, "Check result"));
        tab_to(&mut d, "goal-reconnect:remote", "Check result");
        d.keys("enter");
        assert!(has(d.win, Role::Button, "Check assignment"));
        d.win.simulate_input("127.0.0.1:4567");
        d.keys("enter");
        let (_, Request::GoalTask { operation }, None) = next(&d) else {
            panic!()
        };
        assert!(matches!(*operation, LinkedGoalTask::Status { task, .. } if task == "remote"));
    } else {
        assert!(!has(d.win, Role::Button, "Check result"));
    }
}

#[gpui::test]
fn the_goal_identifies_work_that_continues_independently_after_stop(cx: &mut TestAppContext) {
    independent_receipt(cx, "working", "Working");
}

#[gpui::test]
fn the_goal_identifies_a_completed_assignment_made_independent(cx: &mut TestAppContext) {
    independent_receipt(cx, "done", "Done");
}

#[gpui::test]
fn the_remote_answer_and_the_reason_its_local_report_is_on_hold_appear_together(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    let mut data = pending_stop(&mut d);
    let goal = &mut data["goals"][0];
    goal["revision"] = json!(1);
    goal["state"] = json!("open");
    goal["change"] = json!("add");
    goal["pending_stops"] = json!([]);
    let status = &mut data["status"]["g-map"];
    status["kind"] = json!("review");
    status["next"] = json!("Check the results waiting to return.");
    let task = &mut status["tasks"][0];
    let reason = "Report on hold. You declined a request. Review the remaining work before sending a new message.";
    task["waiting"] = json!(reason);
    task["state"] = json!("done");
    task["paired"]["excerpt"] = json!("Finding 1");
    task["paired"]["view"]["state"] = json!("done");
    task["paired"]["view"]["unconfirmed"] = json!(false);
    deliver(&d.view, d.win, data);
    assert!(has(d.win, Role::Status, "On Writer · Writer · Done"));
    assert!(has(d.win, Role::Status, reason));
    assert!(!has(d.win, Role::Button, "Retry contact"));
}

#[gpui::test]
fn disconnecting_during_lookup_lets_the_person_fetch_linked_machines_again(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("l");
    let (initial, Request::Links { .. }, None) = next(&d) else {
        panic!()
    };
    deliver_event(&d.view, d.win, AgentEvent::Disconnected);
    let mut connected = connected_before_first_model();
    let AgentEvent::Connected { preserved_thread, .. } = &mut connected else {
        panic!()
    };
    *preserved_thread = Some("t-1".into());
    deliver_event(&d.view, d.win, connected);
    d.receive(1);
    assert!(has(d.win, Role::Button, "Send to machine"));
    d.keys("l");
    let (fresh, Request::Links { .. }, None) = next(&d) else {
        panic!()
    };
    assert_ne!(initial, fresh);
    deliver_event(
        &d.view,
        d.win,
        response(initial, Ok(PairedGoalAnswer::Links(vec![link()]))),
    );
    assert!(!has(d.win, Role::Button, "Choose Writer"));
    deliver_event(
        &d.view,
        d.win,
        response(fresh, Ok(PairedGoalAnswer::Links(vec![link()]))),
    );
    assert!(has(d.win, Role::Button, "Choose Writer"));
}

#[gpui::test]
fn an_offer_for_an_address_the_person_replaced_cannot_be_chosen(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    let serial = inspect(&mut d);
    d.keys("backspace");
    d.win.simulate_input("8");
    d.win.run_until_parked();
    deliver_event(&d.view, d.win, response(serial, Ok(offer())));
    assert!(!has(d.win, Role::Button, "Choose"));
    assert!(has(d.win, Role::Button, "Check destination"));
    d.keys("enter");
    let (fresh, Request::GoalTask { operation }, None) = next(&d) else {
        panic!()
    };
    assert_ne!(fresh, serial);
    assert!(matches!(*operation, LinkedGoalTask::Targets { address, .. } if address.to_string() == "127.0.0.1:4568"));
    deliver_event(&d.view, d.win, response(fresh, Ok(offer())));
    assert!(has(d.win, Role::Button, "Choose"));
}

#[gpui::test]
fn a_failed_machine_lookup_returns_to_the_goal_for_a_fresh_attempt(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("l");
    let (serial, Request::Links { .. }, None) = next(&d) else {
        panic!()
    };
    let message = "Could not read linked projects. Try again.";
    deliver_event(&d.view, d.win, response(serial, Err(message.into())));
    assert!(has(d.win, Role::Alert, message));
    assert!(has(d.win, Role::Button, "Send to machine"));
    d.keys("l");
    let (retry, Request::Links { .. }, None) = next(&d) else {
        panic!()
    };
    assert_ne!(serial, retry);
    deliver_event(
        &d.view,
        d.win,
        response(retry, Ok(PairedGoalAnswer::Links(vec![link()]))),
    );
    assert!(!has(d.win, Role::Alert, message));
    assert!(has(d.win, Role::Button, "Choose Writer"));
}
