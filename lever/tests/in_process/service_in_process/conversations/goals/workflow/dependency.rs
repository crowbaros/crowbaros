use super::*;

const SOURCE: &str = "Locate the reference in the chapter.";
const RESULT: &str = "The river crossing is on page 17.";
const NOTE: &str = "Write a note citing the page you received.";
const CITATION: &str = "River crossing (p. 17).";

fn prompt(book: &mut Book, child: &str) -> String {
    book.harness.set_session_effort(
        child,
        EffortSelector {
            current: "high".into(),
            options: vec![EffortOption {
                id: "high".into(),
                name: "High".into(),
            }],
        },
    );
    drive_harness_start(&mut book.svc, &mut book.log, child);
    book.harness.set_session_mode(child, "ask-first");
    book.harness.buffer_events(child, [HarnessEvent::Initialized]);
    book.svc.on_harness_readable(&mut book.log);
    book.harness.push_event(HarnessEvent::SessionReady {
        thread_id: child.into(),
        session_id: child.into(),
        afresh: false,
        catalog: Some(one_model_catalog("writer")),
        current_model: Some("writer".into()),
    });
    book.svc.on_harness_readable(&mut book.log);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, child, 1);
    let [(1, text)]: [(u64, String); 1] = send_prompts(book, child).try_into().unwrap() else {
        panic!("expected a first turn")
    };
    text
}

fn tasks(book: &mut Book, thread: &str, id: &Value, ready: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + LIMIT;
    loop {
        book.svc.on_wake(&mut book.log);
        let page = book.call(json!({"op":"tasks","thread":thread}));
        let tasks = page["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 2, "{page}");
        let row = tasks.iter().find(|row| row["id"] == *id).unwrap();
        if ready(row) {
            return row.clone();
        }
        assert!(Instant::now() < deadline, "{page}");
        std::thread::yield_now();
    }
}

pub(super) fn prepare(book: &mut Book) {
    catalog::read_catalog(
        &mut book.svc,
        &book.harness,
        &mut book.log,
        book.folder.to_str().unwrap(),
        "writer",
        "high",
    );
}

fn assign(book: &mut Book, thread: &str, turn: u64) -> Value {
    let request = json!({
        "op":"delegate","thread":thread,"turn":turn,"key":"check-citation","report":"group",
        "assignments":[
            {"instance":"fake","model":"writer","effort":"high","brief":SOURCE,"workspace":{"type":"root"}},
            {"instance":"fake","model":"writer","effort":"high","brief":NOTE,"workspace":{"type":"root"},"after":[1]}
        ]
    });
    let given = book.call_as(TERMINAL, &request);
    assert_eq!(given["reply"], "delegated", "{given}");
    let first = &given["tasks"][0];
    let next = &given["tasks"][1];
    assert_eq!(next["after"], json!([first["task"]]), "{given}");
    assert!(next.get("child").is_none(), "{given}");
    let child = first["child"].as_str().unwrap();
    assert!(prompt(book, child).starts_with(SOURCE));
    let waiting = tasks(book, thread, &next["task"], |_| true);
    assert_eq!(waiting["state"], "starting", "{waiting}");
    assert_eq!(waiting["after"][0]["task"], first["task"], "{waiting}");
    assert_eq!(waiting["after"][0]["state"], "working", "{waiting}");
    assert!(waiting.get("child").is_none(), "{waiting}");
    given
}

pub(super) fn complete(book: &mut Book, thread: &str, turn: u64) -> Value {
    let given = assign(book, thread, turn);
    let source = &given["tasks"][0];
    let note = &given["tasks"][1]["task"];
    end_turn(book, source["child"].as_str().unwrap(), 1, RESULT, TurnOutcome::Done);
    let started = tasks(book, thread, note, |row| row["child"].is_object());
    let child = started["child"]["thread"].as_str().unwrap();
    let text = prompt(book, child);
    assert!(text.starts_with(NOTE), "{text}");
    let results: Vec<Value> = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["task"], source["task"]);
    assert_eq!(results[0]["answer"], RESULT);
    end_turn(book, child, 1, CITATION, TurnOutcome::Done);
    let done = tasks(book, thread, note, |row| row["ended"].is_number());
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["excerpt"], CITATION);
    given
}

pub(super) fn held(book: &mut Book, thread: &str, given: &Value) -> Vec<Value> {
    let page = book.call_as(TERMINAL, &json!({"op":"tasks","thread":thread}));
    let saved = page["tasks"].as_array().unwrap();
    assert_eq!(saved.len(), 2);
    for (index, expected) in [RESULT, CITATION].into_iter().enumerate() {
        let id = &given["tasks"][index]["task"];
        let task = saved.iter().find(|row| row["id"] == *id).unwrap();
        assert_eq!(task["group"], given["group"]);
        assert_eq!(task["child"]["turn"], 1, "{task}");
        assert_eq!(task["state"], "done", "{task}");
        assert_eq!(task["excerpt"], expected);
        assert_eq!(task["recovery"]["state"], "held", "{task}");
    }
    saved.clone()
}

#[test]
fn g9_a_failed_reference_check_never_starts_the_citation() {
    let mut book = Book::open();
    prepare(&mut book);
    let thread = book.idle();
    let [goal, _] = book.two_goals(&thread);
    let send = book.goal_work(&thread, &goal, "check", requests::CITATION_REQUEST);
    assert_eq!(book.call_as(TERMINAL, &send)["turn"], 2);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    let given = assign(&mut book, &thread, 2);
    let child = given["tasks"][0]["child"].as_str().unwrap();
    end_turn(
        &mut book,
        child,
        1,
        RESULT,
        TurnOutcome::Failed("Could not verify the page.".into()),
    );
    let failed = tasks(&mut book, &thread, &given["tasks"][1]["task"], |row| {
        row["ended"].is_number()
    });
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(failed["after"][0]["state"], "failed", "{failed}");
    assert!(failed.get("child").is_none(), "{failed}");
    assert!(
        !book
            .harness
            .calls()
            .iter()
            .any(|call| { matches!(call, RecordedCall::SendPrompt { text, .. } if text.starts_with(NOTE)) })
    );
}
