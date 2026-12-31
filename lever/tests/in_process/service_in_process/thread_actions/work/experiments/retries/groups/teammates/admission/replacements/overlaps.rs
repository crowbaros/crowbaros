use super::*;

fn teammate_card(pair: &mut Pair, assignments: &[Value]) -> Value {
    let mut request = asking::request("partial", assignments);
    request["report"] = json!("group");
    let call = tool(pair, "main", "delegate", request);
    let outcome = pair
        .service
        .handle_request_from(TOOL + 1, false, true, Some(pair.peer), &call, &mut pair.log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    pair.wait_for_request_card()
}

#[test]
fn approving_a_teammate_cannot_erase_a_refused_readers_limit_in_either_order() {
    for has_role in [true, false] {
        for (overlap, teammate_first) in [(false, true), (true, true), (true, false)] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let mut work = failed_group(&[reader]);
            let other = named(asking::asks("opencode", "files-only"), "researcher");
            let missing = as_reviewer(
                with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
                has_role,
            );
            let first = group_card(&mut work, "teammate", &[other.clone(), asking::assign("fake")]);
            let pair = &mut work.pair;
            let partial = [other.clone(), missing];
            let second = overlap.then(|| teammate_card(pair, &partial));
            let answer = |pair: &mut Pair, peer, card: &Value| {
                assert_eq!(pair.answer(card, "once")["reply"], "ok");
                asking::receipt(&project_reply(&mut pair.service, &mut pair.log, peer))
            };
            let (one, two) = if teammate_first {
                let one = answer(pair, TOOL, &first);
                let second = second.unwrap_or_else(|| teammate_card(pair, &partial));
                (one, answer(pair, TOOL + 1, &second))
            } else {
                let two = answer(pair, TOOL + 1, &second.unwrap());
                (answer(pair, TOOL, &first), two)
            };
            assert!(two["tasks"][1]["refusal"].is_string(), "{two}");
            let model = other["model"].as_str().unwrap();
            for (task, model) in [
                (&one["tasks"][0], model),
                (&one["tasks"][1], MODEL),
                (&two["tasks"][0], model),
            ] {
                let child = task["child"].as_str().unwrap();
                work.opens(child, 1, model);
                work.finishes(child, 1);
            }
            finish_report(&mut work, 2);
            let choice = as_reviewer(asking::assign("opencode"), has_role);
            let given = asking::receipt(&asking::reply(&mut work.pair, asking::request("default", &[choice])));
            assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
        }
    }
}

#[test]
fn a_partial_approval_cannot_replace_the_remaining_twin_after_its_reader_was_replaced() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let mut work = failed_group_in(&[reader.clone(), reader.clone()], true);
        std::fs::write(work.pair.project.join("text"), "original").unwrap();
        copies::repository(&work.pair.project);
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let mut missing = reader;
        missing.as_object_mut().unwrap().remove("access");
        missing["files"] = json!(["text"]);
        let first = group_card(&mut work, "writer", &[writer, missing.clone(), asking::assign("fake")]);
        let other = named(
            with("opencode", &json!({"access":"parent","workspace":{"type":"copy"}})),
            "researcher",
        );
        let pair = &mut work.pair;
        let second = teammate_card(pair, &[other, missing]);
        pair.service.hold_copies_for_test(true);
        assert_eq!(pair.answer(&second, "once")["reply"], "ok");
        assert!(pair.until("the copy begins", |p| !p.copies().is_empty()).is_empty());
        let started = allow_group(&mut work, &first);
        assert_eq!(started["tasks"][0]["access"], "parent", "{started}");
        assert!(started["tasks"][1]["refusal"].is_string(), "{started}");
        assert_eq!(standing_limits(&work), 1);
        let pair = &mut work.pair;
        let before = asking::tasks(pair);
        pair.service.hold_copies_for_test(false);
        let reply = project_reply(&mut pair.service, &mut pair.log, TOOL + 1);
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(asking::tasks(pair), before);
        assert_eq!(standing_limits(&work), 1);
    }
}

#[test]
fn withdrawing_one_twin_leaves_the_other_its_own_retry() {
    for (approve, before_answer) in [(false, false), (true, false), (true, true)] {
        let mut work = failed_group_in(&[asking::assign("fake"), asking::assign("fake")], true);
        let pair = &mut work.pair;
        std::fs::write(pair.project.join("text"), "original").unwrap();
        copies::repository(&pair.project);
        pair.service.hold_copies_for_test(true);
        let first = asking::request("first", &[copies::copying(&json!({}))]);
        let call = tool(pair, "main", "delegate", first);
        let outcome = pair
            .service
            .handle_request_from(TOOL + 1, false, true, Some(pair.peer), &call, &mut pair.log);
        assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
        assert!(
            pair.until("the first copy begins", |p| !p.copies().is_empty())
                .is_empty()
        );
        if approve {
            asking::ask_before(pair);
        }
        let request = asking::request("second", &[asking::assign("fake")]);
        let card = if approve {
            Some(asking::card(pair, request))
        } else {
            pair.begins(request);
            None
        };
        let release = (!before_answer).then(|| {
            if let Some(card) = &card {
                assert_eq!(pair.answer(card, "once")["reply"], "ok");
            }
            pair.service.hold_assignment_for_test(TOOL, false).unwrap()
        });
        pair.service.end_copies_as_changing_for_test();
        pair.service.hold_copies_for_test(false);
        let first = project_reply(&mut pair.service, &mut pair.log, TOOL + 1);
        assert_eq!(first["ok"], false, "{first}");
        if let Some(release) = release {
            release(&mut pair.service);
        } else {
            assert_eq!(pair.answer(&card.unwrap(), "once")["reply"], "ok");
        }
        let second = asking::receipt(&pair.next());
        assert!(second["tasks"][0]["child"].is_string(), "{second}");
        assert_eq!(pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
    }
}
