use super::*;

mod permission;
mod received;

const QUESTION: &str = "Quote the atlas entry";
const ORDINARY: &str = "Earlier unrelated message";
const PART: &str = "stepping stone";
const LATER: &str = "The appendix lists the ferry timetable.";

fn keep_later(project: &mut Project) -> Atlas {
    let kept = call(
        &mut project.peer,
        json!({"op":"keep-note","project":project.project,"draft":{"kind":"fact","text":LATER}}),
    );
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    Atlas {
        note: kept["note"]["note"].as_str().unwrap().to_owned(),
        source: None,
    }
}

fn read(arguments: Value) -> Value {
    json!({"name":"read_thread","arguments":arguments})
}

fn activity(thread: &str, turn: u64) -> Value {
    read(json!({"thread_id":thread,"view":"activity","turn":turn}))
}

fn detail(thread: &str, turn: u64) -> Value {
    read(json!({"thread_id":thread,"view":"activity","turn":turn,
        "text_offset":ENTRY.find(PART).unwrap(),"max_chars":PART.len()}))
}

fn ordinary_thread(peer: &mut UnixStream, project: &Value, folder: &Path) -> String {
    let sent = call(
        peer,
        json!({"op":"send","instance":"fixture","model":"fixture",
        "mode":"unrestricted","project":project,"cwd":folder,"text":ORDINARY}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    assert_eq!(text_of(&turn_events(peer, thread, 1)), "answered");
    let sent = call(peer, json!({"op":"send","thread":thread,"text":QUESTION}));
    assert_eq!(sent["turn"], 2, "{sent}");
    assert_eq!(text_of(&turn_events(peer, thread, 2)), ENTRY);
    thread.into()
}

fn quoted_turn(project: &mut Project) -> u64 {
    let turn = project.linked("atlas", QUESTION);
    assert_eq!(text_of(&turn_events(&mut project.peer, &project.parent, turn)), ENTRY);
    turn
}

pub(super) fn move_parent(project: &mut Project, dir: &Path, other: &Path) {
    waits::restart(project, dir, other, 0);
    for instance in ["fixture", "other"] {
        call(
            &mut project.peer,
            json!({"op":"models","instance":instance,"cwd":project.folder}),
        );
    }
    let moved = open(&mut project.peer, &project.parent);
    let events = turn_events(&mut project.peer, &project.parent, moved);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    let sent = prompts(other);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("Review the index"), "{sent:?}");
    assert!(!sent[0].contains(PART), "{sent:?}");
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Answer,
    Detail,
    Wait,
    Ordinary,
}

fn after_move(change: Change) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, true);
    let quote = quoted_turn(&mut project);
    let ordinary = ordinary_thread(&mut project.peer, &project.project, &project.folder);
    let source = project.linked("plan", "Wait for the atlas proof");
    let plan = tool_results(&mut project.peer, &project.parent, source);
    assert_eq!(plan["replies"][0]["note"], ENTRY, "{plan}");
    plans::notify(&project);
    waits::after_return(&mut project, ENTRY);
    let returned = source + 1;
    atlas.change(&mut project, change);
    move_parent(&mut project, &dir.0, &other.0);
    let parent = &project.parent;
    let cases = [
        (parent, Page::Answer, read(json!({"view":"messages","turn":quote}))),
        (parent, Page::Answer, activity(parent, quote)),
        (parent, Page::Detail, detail(parent, quote)),
        (&ordinary, Page::Answer, read(json!({"thread_id":ordinary,"turn":2}))),
        (&ordinary, Page::Answer, activity(&ordinary, 2)),
        (&ordinary, Page::Detail, detail(&ordinary, 2)),
        (parent, Page::Wait, read(json!({"turn":returned}))),
        (parent, Page::Wait, activity(parent, returned)),
        (parent, Page::Ordinary, read(json!({"before_turn":quote,"limit":1}))),
        (
            &ordinary,
            Page::Ordinary,
            read(json!({"thread_id":ordinary,"before_turn":2,"limit":1})),
        ),
    ];
    let calls = cases.iter().map(|(_, _, call)| call).collect::<Vec<_>>();
    let turn = send_calls(&other.0, &mut project.peer, parent, json!(calls));
    let answer = tool_results(&mut project.peer, parent, turn);
    let pages = answer["replies"].as_array().unwrap();
    assert_eq!(pages.len(), cases.len(), "{answer}");
    let mut unexpected = Vec::new();
    for ((target, kind, call), page) in cases.iter().zip(pages) {
        assert_eq!(page["thread_id"], **target, "{page}");
        assert_eq!(page["turns"].as_array().map(Vec::len), Some(1), "{page}");
        let row = &page["turns"][0];
        let current = change == Change::Keep;
        let expected = current && *kind != Page::Ordinary;
        if page.to_string().contains(PART) != expected {
            unexpected.push(call);
        }
        match kind {
            Page::Answer => {
                assert_eq!(row["message"], QUESTION, "{row}");
                if current {
                    assert_eq!(row["answer"], ENTRY);
                }
            }
            Page::Wait => assert_eq!(row["origin"], "wait", "{row}"),
            Page::Ordinary => {
                assert_eq!(row["message"], ORDINARY);
                assert_eq!(row["answer"], "answered");
            }
            Page::Detail if current => {
                assert_eq!(row["answer"], PART);
                assert_eq!(page["next_text_offset"], ENTRY.find(PART).unwrap() + PART.len());
            }
            Page::Detail => {}
        }
    }
    for (thread, n) in [(parent, quote), (&ordinary, 2)] {
        let history = resume(&mut project.peer, thread);
        let original = &history["turns"][n as usize - 1];
        assert_eq!(original["message"], QUESTION);
        assert_eq!(original["answer"], ENTRY);
    }
    let history = resume(&mut project.peer, parent);
    assert!(
        history["turns"][returned as usize - 1]["message"]
            .as_str()
            .unwrap()
            .contains(ENTRY)
    );
    assert!(unexpected.is_empty(), "Unexpected note visibility in {unexpected:?}");
    if change != Change::Keep {
        atlas.private(&answer.to_string());
    }
}

#[test]
fn goal_handoff_boundary_an_explicit_history_read_can_open_current_notes_after_a_move() {
    after_move(Change::Keep);
}

#[test]
fn goal_handoff_boundary_an_explicit_history_read_cannot_recover_a_forgotten_note_after_a_move() {
    after_move(Change::Forget);
}

#[test]
fn goal_handoff_boundary_an_explicit_history_read_cannot_recover_a_corrected_note_after_a_move() {
    after_move(Change::Correct);
}

#[test]
fn goal_handoff_boundary_an_explicit_history_read_loses_the_archived_passage_after_a_move() {
    after_move(Change::Archive);
}

#[test]
fn goal_handoff_boundary_an_explicit_history_read_loses_the_deleted_passage_after_a_move() {
    after_move(Change::Delete);
}

#[test]
fn goal_handoff_boundary_a_queued_brief_and_replayed_receipt_keep_only_the_first_lookup() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let later = keep_later(&mut project);
    let mut request = parent_access("proofs", &["part 1", "Private review"]);
    request["arguments"]["assignments"][1]["after"] = json!([1]);
    fs::write(
        dir.0.join("tool-calls"),
        json!([
            {"name":"find_notes","arguments":{"search":"atlas"}},
            request,
            {"name":"find_notes","arguments":{"search":"ferry"}},
            request
        ])
        .to_string(),
    )
    .unwrap();
    let source = project.linked("proofs", "Use the review tools");
    let answer = tool_results(&mut project.peer, &project.parent, source);
    let replies = &answer["replies"];
    for (page, text) in [(&replies[0], ENTRY), (&replies[2], LATER)] {
        assert_eq!(page["matches"], 1, "{page}");
        assert_eq!(page["notes"][0]["text"], text);
    }
    let tasks = &replies[1]["tasks"];
    assert!(tasks[0]["child"].is_string(), "{answer}");
    assert_eq!(tasks[1]["after"], json!([tasks[0]["task"]]));
    assert!(tasks[1]["child"].is_null());
    assert_eq!(replies[1], replies[3]);
    wait_until("the first proof to start", || dir.0.join("ready-1").exists());
    later.change(&mut project, Change::Forget);
    fs::write(dir.0.join("release-1"), "").unwrap();
    let results = report(&mut project.peer, &project.parent, source);
    assert_eq!(results.len(), 2, "{results:?}");
    assert_eq!(results[0]["answer"], "Finding 1", "{results:?}");
    assert_eq!(results[1]["answer"], "Independent answer", "{results:?}");
    expect_delivery(&store(&project.lever), "delivered");
    atlas.change(&mut project, Change::Forget);
    for task in tasks.as_array().unwrap() {
        let hidden = delivery::read_again(&mut project, &dir.0, &task["task"]);
        assert!(hidden["answer"].is_null(), "{hidden}");
        explains_missing_note(&hidden["note"]);
    }
}
