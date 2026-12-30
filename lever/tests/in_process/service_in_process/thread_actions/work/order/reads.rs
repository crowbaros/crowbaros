use super::*;

fn due_without_models() -> Plan {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    refresh(&mut working.pair, "opencode");
    answer_models_asked(&mut working.pair, "house/large");
    let paid = with("opencode", &json!({"model":"house/large"}));
    let mut last = paid.clone();
    last["after"] = json!([1]);
    let mut plan = Plan::on(working, "each", &[paid, last]);
    plan.open(0);
    let off = json!({"op":"set-free-models","instance":"opencode","enabled":false});
    assert_eq!(by_person(&mut plan.working.pair, &off)["reply"], "free-models");
    plan.working.pair.harness.take_calls();
    plan.ends(0, "Twelve calls.", TurnOutcome::Done);
    let pair = &mut plan.working.pair;
    pair.wait_for(|call| matches!(call, RecordedCall::Spawn { .. }));
    pair.selected(HarnessEvent::Initialized);
    plan
}

fn asks_models(call: &RecordedCall) -> bool {
    matches!(call, RecordedCall::ProbeModels { .. })
}

fn asks_efforts(call: &RecordedCall) -> bool {
    matches!(call, RecordedCall::ProbeEfforts { .. })
}

fn takes(plan: &mut Plan, answer: HarnessEvent) {
    let idle = plan.working.pair.service.wait_poll_fds();
    plan.working.pair.selected(answer);
    plan.until("the checks after an answer end", |plan| {
        let checks = plan.working.pair.service.wait_poll_fds();
        checks.iter().all(|check| idle.contains(check))
    });
}

fn answers_models(plan: &mut Plan, answer: Result<ModelCatalog, String>) {
    let RecordedCall::ProbeModels { cwd } = plan.working.pair.wait_for(asks_models) else {
        unreachable!()
    };
    takes(plan, HarnessEvent::ModelsProbed { cwd, result: answer });
}

fn answers_efforts(plan: &mut Plan, answer: Result<Vec<EffortOption>, String>) {
    let RecordedCall::ProbeEfforts { cwd, model } = plan.working.pair.wait_for(asks_efforts) else {
        unreachable!()
    };
    let target = EffortTarget::new(cwd, model);
    takes(plan, HarnessEvent::EffortsProbed { target, result: answer });
}

fn rests_for(plan: &mut Plan, seconds: u64, failed: Instant) {
    plan.rest();
    let pair = &mut plan.working.pair;
    let calls = pair.harness.calls();
    let asked = calls.iter().any(|call| asks_models(call) || asks_efforts(call));
    let wait = pair.service.poll_timeout_ms();
    let rest = Duration::from_secs(seconds);
    let left = rest.saturating_sub(failed.elapsed());
    if !left.is_zero() {
        assert!(!asked, "{calls:?}");
        let expected = left.as_millis()..=rest.as_millis();
        assert!(
            expected.contains(&u128::try_from(wait).unwrap()),
            "{wait} of {expected:?}"
        );
        assert_eq!(plan.row(1)["state"], "starting");
    }
    let pair = &mut plan.working.pair;
    pair.service.advance_waiting_tasks_after(rest, &mut pair.log);
}

fn high() -> Vec<EffortOption> {
    vec![EffortOption {
        id: "high".into(),
        name: "High".into(),
    }]
}

fn without_efforts() -> ModelCatalog {
    let mut offered = one_model_catalog("house/large");
    offered.efforts.clear();
    offered
}

#[test]
fn models_and_efforts_are_each_read_at_once_and_again_after_a_rest() {
    for (failed_models, failed_efforts) in [(0, 0), (1, 0), (1, 2), (2, 2), (0, 3), (3, 0)] {
        let mut plan = due_without_models();
        let rest = |plan: &mut Plan, failed: usize, since: Instant| {
            if let Some(seconds) = [2, 8].get(failed) {
                rests_for(plan, *seconds, since);
            }
        };
        for failed in 0..failed_models {
            let since = Instant::now();
            answers_models(&mut plan, Err("It broke.".into()));
            rest(&mut plan, failed, since);
        }
        if failed_models < 3 {
            answers_models(&mut plan, Ok(without_efforts()));
            for failed in 0..failed_efforts {
                let since = Instant::now();
                answers_efforts(&mut plan, Err("It broke.".into()));
                rest(&mut plan, failed, since);
            }
        }
        if failed_models < 3 && failed_efforts < 3 {
            answers_efforts(&mut plan, Ok(high()));
            plan.started(1);
        } else {
            plan.until("a task ends", |plan| plan.row(1).get("ended").is_some());
            let row = plan.row(1);
            assert_eq!(row["state"], "failed", "{row}");
        }
    }
}
