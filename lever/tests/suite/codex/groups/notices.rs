use super::*;

fn note(peer: &mut UnixStream) -> Value {
    read_until(peer, |event| {
        assert_ne!(event["event"], "done", "{event}");
        event["event"] == "note"
    })
}

#[test]
fn each_of_three_results_reaches_the_working_parent_in_its_turn_before_one_report() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = review_parent(&dir.0);
    let mut watcher = handshake(&lever.surface);
    resume(&mut watcher, &parent);
    let (_, receipt) = group(&mut peer, &dir.0, &parent, &["part 1", "part 2", "part 3"]);
    crate::common::wait_until("the reviews to start", || {
        (1..=3).all(|n| dir.0.join(format!("ready-{n}")).exists())
    });
    let sent = call(&mut peer, json!({"op":"send","thread":parent,"text":"wait"}));
    let turn = sent["turn"].as_u64().unwrap();
    read_until(&mut watcher, |event| {
        event["event"] == "text" && event["text"] == "waiting"
    });
    for (at, left) in [
        (2, "2 other tasks are still running"),
        (1, "1 other task is still running"),
        (3, "No other task is running"),
    ] {
        std::fs::write(dir.0.join(format!("release-{at}")), "").unwrap();
        let told = note(&mut watcher);
        assert_eq!(told["turn"], turn, "{told}");
        assert!(
            told["text"].as_str().unwrap().ends_with(&format!("finished. {left}.")),
            "{told}"
        );
        assert_eq!(told["told"]["at"], "waiting".len(), "{told}");
        let heard = std::fs::read_to_string(dir.0.join("notices")).unwrap();
        let said: String = serde_json::from_str(heard.lines().last().unwrap()).unwrap();
        let task = receipt["tasks"][at - 1]["task"].as_str().unwrap();
        assert!(said.contains(task) && !said.contains("Finding"), "{said}");
    }
    assert_eq!(
        std::fs::read_to_string(dir.0.join("notices")).unwrap().lines().count(),
        3
    );
    let ended = call(&mut peer, json!({"op":"send","thread":parent,"text":"finish"}));
    assert_eq!(ended["reply"], "steered", "{ended}");
    let results = report(&mut watcher, &parent, turn);
    assert_eq!(results.len(), 3, "{results:?}");
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn a_task_the_person_resumes_is_announced_and_reported_again_when_it_ends() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = recovery::before_dispatch(&dir.0);
    store(&lever)
        .execute("UPDATE task_groups SET report='each'", [])
        .unwrap();
    let mut watcher = handshake(&lever.surface);
    resume(&mut watcher, &parent);
    let sent = call(&mut peer, json!({"op":"send","thread":parent,"text":"wait"}));
    let turn = sent["turn"].as_u64().unwrap();
    let told = note(&mut watcher);
    assert_eq!(
        told["text"].as_str().unwrap().matches("was interrupted").count(),
        3,
        "{told}"
    );
    let current = recovery::tasks(&mut peer, &parent);
    let one = recovery::decision(&parent, &current[1], json!({"kind":"resume","task":held[1]["id"]}));
    assert_eq!(call(&mut peer, one)["reply"], "ok");
    crate::common::wait_until("the second prompt", || dir.0.join("ready-2").exists());
    std::fs::write(dir.0.join("release-2"), "").unwrap();
    let told = note(&mut watcher);
    assert!(told["text"].as_str().unwrap().contains("finished."), "{told}");
    let ended = call(&mut peer, json!({"op":"send","thread":parent,"text":"finish"}));
    assert_eq!(ended["reply"], "steered", "{ended}");
    let results = report(&mut watcher, &parent, turn);
    assert_eq!(results.len(), 1, "{results:?}");
    assert_eq!(results[0]["id"], held[1]["id"]);
    expect_delivery(&store(&lever), "held");
}

#[test]
fn closing_a_group_reports_interrupted_work_the_parent_has_already_read() {
    for choice in ["each", "group"] {
        let dir = TempDir::new();
        let (lever, mut peer, parent, held) = recovery::before_dispatch(&dir.0);
        let db = store(&lever);
        db.execute("UPDATE task_groups SET report=?1", [choice]).unwrap();
        let mut watcher = handshake(&lever.surface);
        resume(&mut watcher, &parent);
        let reads: Vec<_> = held
            .as_array()
            .unwrap()
            .iter()
            .map(|task| json!({"name":"task_result","arguments":{"task":task["id"]}}))
            .collect();
        std::fs::write(dir.0.join("tool-calls"), json!(reads).to_string()).unwrap();
        let sent = call(
            &mut peer,
            json!({"op":"send","thread":parent,"text":"Use the review tools"}),
        );
        let turn = sent["turn"].as_u64().unwrap();
        read_until(&mut watcher, |event| event["event"] == "done" && event["turn"] == turn);
        let read: i64 = db
            .query_row("SELECT count(*) FROM tasks WHERE read_turn=?1", [turn as i64], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(read, 3);
        let current = recovery::tasks(&mut peer, &parent);
        let close = recovery::decision(&parent, &current[0], json!({"kind":"return-results"}));
        assert_eq!(call(&mut peer, close)["reply"], "ok");
        let results = report(&mut watcher, &parent, turn);
        assert_eq!(results.len(), 3, "{choice}: {results:?}");
        assert!(
            results.iter().all(|result| result["state"] == "interrupted"),
            "{results:?}"
        );
        expect_delivery(&db, "delivered");
    }
}
