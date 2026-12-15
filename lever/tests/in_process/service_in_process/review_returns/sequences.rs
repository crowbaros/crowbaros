use super::*;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Finish {
    First,
    Second,
    Parent,
    Correction,
}

#[derive(Clone, Copy, Debug)]
enum Boundary {
    StopThenRestart,
    RestartThenStop,
    ChangeHarness,
}

#[test]
fn two_answers_wait_for_the_person_and_only_return_once_across_stop_move_and_restart() {
    use Finish::*;
    let mut prefixes = VecDeque::from([Vec::new()]);
    while let Some(order) = prefixes.pop_front() {
        for boundary in [Boundary::StopThenRestart, Boundary::RestartThenStop] {
            replay(&order, boundary);
        }
        if order.len() == 3 && !order.contains(&Correction) {
            replay(&order, Boundary::ChangeHarness);
        }
        for event in [First, Second, Parent, Correction] {
            if !order.contains(&event) && (event != Correction || order.contains(&Parent)) {
                let mut next = order.clone();
                next.push(event);
                prefixes.push_back(next);
            }
        }
    }
}

fn replay(order: &[Finish], boundary: Boundary) {
    use Finish::*;
    let trace = format!("{order:?} then {boundary:?}");
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, first) = collecting(&dir);
    let second = second_assignment(&mut svc, &handle, &mut log, &db, "group", 1);
    working_parent(&mut svc, &handle, &mut log);
    let correction = json!({"op":"send","thread":"parent","text":"Use the second draft"});
    let receipt = svc.handle_request(1, true, false, &correction, &mut log).reply.unwrap();
    assert_eq!(receipt["reply"], "queued", "{trace}: {receipt}");
    for (index, event) in order.iter().enumerate() {
        let (thread, turn) = match event {
            First => (first.as_str(), 1),
            Second => (second.as_str(), 1),
            Parent => ("parent", 2),
            Correction => ("parent", 3),
        };
        finish_turn(&mut svc, &handle, &mut log, thread, turn);
        let messages = returns(&mut svc, &mut log);
        let prefix = &order[..=index];
        let both = prefix.contains(&First) && prefix.contains(&Second);
        let delivered = both && prefix.contains(&Correction);
        let expected = if delivered {
            "delivered"
        } else if both {
            "ready"
        } else {
            "collecting"
        };
        assert_eq!(task_delivery(&db), expected, "{prefix:?}");
        assert_eq!(messages.len(), usize::from(delivered), "{prefix:?}");
        assert_eq!(saved_returns(&db), i64::from(delivered), "{prefix:?}");
        if *event == Parent {
            let message: String = db
                .query_row(
                    "SELECT message FROM turns WHERE thread_id='parent' AND turn_number=3",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(message, "Use the second draft", "{prefix:?}");
        }
        if delivered {
            let text = messages[0]["text"].as_str().unwrap();
            assert_eq!(messages[0]["turn"], 4, "{prefix:?}");
            assert!(text.contains(&first) && text.contains(&second), "{prefix:?}");
        }
        assert!(returns(&mut svc, &mut log).is_empty(), "{prefix:?}");
    }

    let delivered = order.len() == 4;
    let stop = |svc: &mut Service, log: &mut Log| {
        let request = json!({"op":"stop","thread":"parent","turn":1});
        let reply = svc.handle_request(1, true, false, &request, log).reply.unwrap();
        assert_eq!(reply["reply"], "ok", "{trace}: {reply}");
        assert_eq!(
            task_delivery(&db),
            if delivered { "delivered" } else { "suppressed" },
            "{trace}"
        );
    };
    match boundary {
        Boundary::StopThenRestart => stop(&mut svc, &mut log),
        Boundary::ChangeHarness => {
            db.execute("UPDATE threads SET harness_instance='other' WHERE id='parent'", [])
                .unwrap();
            finish_turn(&mut svc, &handle, &mut log, "parent", 3);
            assert!(returns(&mut svc, &mut log).is_empty(), "{trace}");
            assert_eq!(task_delivery(&db), "held", "{trace}");
        }
        Boundary::RestartThenStop => {}
    }
    drop(svc);
    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    let expected = match boundary {
        _ if delivered => "delivered",
        Boundary::StopThenRestart => "suppressed",
        _ => "held",
    };
    assert_eq!(task_delivery(&db), expected, "{trace}");
    assert!(returns(&mut svc, &mut log).is_empty(), "{trace}");
    if matches!(boundary, Boundary::RestartThenStop) {
        stop(&mut svc, &mut log);
    }
    assert_eq!(saved_returns(&db), i64::from(delivered), "{trace}");
    svc.shutdown(&mut log).unwrap();
}
