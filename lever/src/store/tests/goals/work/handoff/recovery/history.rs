use super::*;
use crate::thread_read::{MAX_THREAD_READ_BYTES, read_thread};
use serde_json::{Value, json};

const PART: &str = "stepping stone";

fn record_activity(store: &Store, turn: u64) {
    store
        .upsert_act(
            &ActPatch {
                thread_id: "book",
                turn_number: turn,
                harness_call_id: "search",
                is_new: true,
                kind: Some("command"),
                title: Some(MARKER),
                state: Some(&ActState::Done),
                detail: Some(MARKER),
                replace_detail: true,
            },
            7,
        )
        .unwrap();
    let request = store
        .insert_request(
            &NewRequest {
                thread_id: "book",
                turn_number: turn,
                act: None,
                subagent: None,
                kind: "command",
                title: MARKER,
                detail: Some(MARKER),
                path: None,
                answers: &[("no".into(), "No".into())],
                questions: &[],
            },
            8,
        )
        .unwrap();
    store
        .end_request(&request.id, &RequestState::Answered, Some("no"), &BTreeMap::new(), 9)
        .unwrap();
    let (_, helper) = store
        .upsert_subagent(
            &SubagentPatch {
                origin: SubagentOrigin::Launch,
                thread_id: "book",
                turn_number: turn,
                harness_session_id: "helper",
                title: Some(MARKER),
                state: Some(SubagentState::Working),
                error: None,
            },
            10,
        )
        .unwrap();
    store
        .append_subagent_message("book", &helper.id, "answer", MARKER, false, 11)
        .unwrap();
    store
        .upsert_subagent_act(
            &SubagentActPatch {
                thread_id: "book",
                subagent_id: &helper.id,
                harness_call_id: "check",
                kind: Some("command"),
                title: Some(MARKER),
                state: Some(&ActState::Done),
                detail: Some(MARKER),
                replace_detail: true,
            },
            12,
        )
        .unwrap();
    store
        .finish_subagent("book", &helper.id, &SubagentState::Failed, Some(MARKER), 13)
        .unwrap();
    store
        .insert_note("book", turn, r#"{"kind":"info"}"#, MARKER, false, 14)
        .unwrap();
    store.append_answer("book", turn, MARKER, 15).unwrap();
    store
        .finish_turn("book", turn, &TurnState::Failed, Some(MARKER), 16)
        .unwrap();
}

fn history(forget: bool) {
    let (mut tree, _, [goal, _]) = setup("goal-history-activity");
    let note = fact(&tree, MARKER, 4);
    let turn = start(&tree, &message(&goal, 1, "lookup")).unwrap();
    tree.store
        .remember_goal_notes("book", turn, std::slice::from_ref(&note))
        .unwrap();
    record_activity(&tree.store, turn);
    if forget {
        tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    }
    tree.reopen();
    let moved = begin_move(&tree, &goal, "second", true);
    tree.store.deliver_goal_handoff("book", moved).unwrap();
    tree.store.prompt_sent("book", moved).unwrap();
    let read = |args| {
        let page = read_thread(
            &tree.store,
            "book",
            moved,
            &[],
            &args,
            MAX_THREAD_READ_BYTES,
            |from, to| tree.store.agent_history_access(from, to).unwrap().is_some(),
        )
        .unwrap();
        serde_json::from_str::<Value>(&page).unwrap()["turns"][0].clone()
    };
    let messages = read(json!({"turn":turn}));
    let activity = read(json!({"turn":turn,"view":"activity"}));
    let detail =
        read(json!({"turn":turn,"view":"activity","text_offset":MARKER.find(PART).unwrap(),"max_chars":PART.len()}));
    assert_eq!(messages["message"], "Read the chapter");
    assert_eq!(activity["message"], "Read the chapter");
    assert_eq!(detail["turn"], turn);
    let record = tree.store.get_thread("book").unwrap().unwrap();
    let original = &record.turns[turn as usize - 1];
    assert_eq!(original.answer, MARKER);
    assert_eq!(original.error.as_deref(), Some(MARKER));
    assert_eq!(original.acts[0].detail.as_deref(), Some(MARKER));
    assert_eq!(original.requests[0].title, MARKER);
    assert_eq!(original.notes[0].text, MARKER);
    assert_eq!(original.subagents[0].messages[0].text, MARKER);
    assert_eq!(original.subagents[0].acts[0].title, MARKER);
    if forget {
        assert!(!json!([messages, activity, detail]).to_string().contains(PART));
    } else {
        assert_eq!(messages["answer"], MARKER);
        assert_eq!(messages["error"], MARKER);
        for (page, expected) in [(&activity, MARKER), (&detail, PART)] {
            assert_eq!(page["answer"], expected);
            assert_eq!(page["error"], expected);
            assert_eq!(page["acts"][0]["title"], MARKER);
            assert_eq!(page["acts"][0]["detail"], expected);
            assert_eq!(page["requests"][0]["title"], MARKER);
            assert_eq!(page["requests"][0]["detail"], expected);
            assert_eq!(page["notes"][0]["text"], expected);
            let helper = &page["subagents"][0];
            assert_eq!(helper["title"], MARKER);
            assert_eq!(helper["messages"][0]["text"], expected);
            assert_eq!(helper["error"], expected);
            assert_eq!(helper["acts"][0]["title"], MARKER);
            assert_eq!(helper["acts"][0]["detail"], expected);
        }
    }
    tree.close();
}

#[test]
fn goal_handoff_boundary_current_history_includes_tools_requests_and_helper_messages() {
    history(false);
}

#[test]
fn goal_handoff_boundary_forgotten_notes_stay_out_of_tools_requests_and_helper_messages() {
    history(true);
}

#[test]
fn goal_handoff_boundary_a_history_page_carries_only_model_text_that_fits_in_the_response() {
    let (tree, _, [goal, _]) = setup("goal-history-cap");
    let note = fact(&tree, MARKER, 4);
    let source = start(&tree, &message(&goal, 1, "source")).unwrap();
    tree.store
        .remember_goal_notes("book", source, std::slice::from_ref(&note))
        .unwrap();
    tree.store
        .upsert_act(
            &ActPatch {
                thread_id: "book",
                turn_number: source,
                harness_call_id: "search",
                is_new: true,
                kind: Some("command"),
                title: Some(&MARKER.repeat(80)),
                state: Some(&ActState::Done),
                detail: Some(MARKER),
                replace_detail: true,
            },
            7,
        )
        .unwrap();
    tree.end("book", &TurnState::Done);
    let reader = start(&tree, &message(&goal, 1, "read")).unwrap();
    let page = |args, limit| {
        let text = read_thread(&tree.store, "book", reader, &[], &args, limit, |from, to| {
            tree.store.agent_history_access(from, to).unwrap().is_some()
        })
        .unwrap();
        assert!(text.len() <= limit);
        serde_json::from_str::<Value>(&text).unwrap()
    };
    let ordinary = page(json!({"turn":source}), MAX_THREAD_READ_BYTES);
    assert_eq!(ordinary["turns"][0]["message"], "Read the chapter");
    assert!(tree.store.note_reader("book", reader).unwrap().is_none());
    let short = page(json!({"view":"activity","limit":2}), 1024);
    assert_eq!(short["turns"].as_array().unwrap().len(), 1, "{short}");
    assert_eq!(short["turns"][0]["turn"], reader);
    assert_eq!(short["response_truncated"], true);
    assert!(tree.store.note_reader("book", reader).unwrap().is_none());
    let args = json!({"turn":source,"view":"activity"});
    let cut = page(args.clone(), 1024);
    assert_eq!(cut["response_truncated"], true);
    assert_eq!(cut["turns"][0]["acts"], json!([]), "{cut}");
    assert!(tree.store.note_reader("book", reader).unwrap().is_none());
    let full = page(args, MAX_THREAD_READ_BYTES);
    assert_eq!(full["turns"][0]["acts"][0]["detail"], MARKER);
    assert!(tree.store.note_reader("book", reader).unwrap().is_some());
    tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    assert!(!tree.store.goal_inputs_visible("book", reader, &[]).unwrap());
    tree.close();
}
