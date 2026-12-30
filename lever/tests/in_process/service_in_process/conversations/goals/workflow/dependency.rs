use super::*;

const SOURCE: &str = "Locate the reference in the chapter.";
const RESULT: &str = "The river crossing is on page 17.";
const NOTE: &str = "Write a note citing the page you received.";
const CITATION: &str = "River crossing (p. 17).";

fn prompt_context(book: &mut Book, child: &str, brief: &str) -> String {
    start_writer(book, child, child, 1);
    let mut prompts = book.harness.calls().into_iter().filter_map(|call| match call {
        RecordedCall::SendPrompt {
            thread_id,
            turn,
            text,
            context,
            ..
        } if thread_id == child => Some((turn, text, context)),
        _ => None,
    });
    let (turn, text, context) = prompts.next().unwrap();
    assert_eq!(turn, 1);
    assert_eq!(text, brief);
    assert!(prompts.next().is_none());
    context.expect("the child receives its assignment context")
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
    prompt_context(book, child, SOURCE);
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
    let context = prompt_context(book, child, NOTE);
    let evidence = context.split_once("</delegated-task>\n").unwrap().1;
    let results = evidence
        .lines()
        .find_map(|line| serde_json::from_str::<Vec<Value>>(line).ok())
        .expect("the citation receives the lookup results");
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
    let goals = Goals::open(&mut book);
    let thread = goals.thread;
    let send = book.goal_work(&thread, &goals.citation, "check", requests::CITATION_REQUEST);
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
