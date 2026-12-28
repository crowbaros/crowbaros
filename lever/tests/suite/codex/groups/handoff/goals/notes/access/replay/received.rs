use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection {
    Answer,
    Detail,
    Opening,
    PastEnd,
    Withheld,
}

fn plan_from_page(selection: Selection) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let (target, quote) = if selection == Selection::Detail {
        (ordinary_thread(&mut project.peer, &project.project, &project.folder), 2)
    } else {
        (project.parent.clone(), quoted_turn(&mut project))
    };
    let later = keep_later(&mut project);
    let next = send_calls(
        &dir.0,
        &mut project.peer,
        &target,
        json!([{"name":"find_notes","arguments":{"search":"ferry"}}]),
    );
    let result = tool_results(&mut project.peer, &target, next);
    assert_eq!(result["replies"][0]["notes"][0]["text"], LATER, "{result}");
    assert_eq!(next, quote + 1);
    if selection == Selection::Withheld {
        atlas.change(&mut project, Change::Forget);
    }
    move_parent(&mut project, &dir.0, &other.0);
    let page = match selection {
        Selection::Answer | Selection::Withheld => read(json!({"before_turn":next,"limit":1})),
        Selection::Detail => detail(&target, quote),
        Selection::Opening => read(json!({"before_turn":quote,"limit":1})),
        Selection::PastEnd => read(json!({"turn":quote,"text_offset":ENTRY.len()+1})),
    };
    let plan = match selection {
        Selection::Answer => ENTRY,
        Selection::Detail => PART,
        _ => "Review the publication schedule",
    };
    let turn = send_calls(
        &other.0,
        &mut project.peer,
        &project.parent,
        json!([page,{"name":"set_wait","arguments":{"on":"time","in_minutes":60,"note":plan}}]),
    );
    let result = tool_results(&mut project.peer, &project.parent, turn);
    let page = &result["replies"][0];
    let row = &page["turns"][0];
    assert_eq!(page["thread_id"], target, "{result}");
    assert_eq!(page["turns"].as_array().map(Vec::len), Some(1), "{page}");
    assert!(!page.to_string().contains(LATER), "{page}");
    match selection {
        Selection::Answer | Selection::Detail => assert_eq!(row["answer"], plan, "{row}"),
        Selection::Opening => {
            assert_eq!(row["message"], ORDINARY);
            assert_eq!(row["answer"], "answered");
        }
        Selection::PastEnd => {
            assert_eq!(row["turn"], quote);
            assert_eq!(row["answer"], "");
        }
        Selection::Withheld => {
            assert_eq!(row["message"], QUESTION);
            atlas.private(&page.to_string());
        }
    }
    let wait = &result["replies"][1];
    assert!(wait["wait"].is_string(), "{result}");
    assert_eq!(wait["note"], plan, "{wait}");
    later.change(&mut project, Change::Forget);
    let listed = call(&mut project.peer, json!({"op":"waits"}));
    assert_eq!(listed["waits"][0]["wait"], wait["wait"]);
    assert_eq!(listed["waits"][0]["note"], plan, "{listed}");
    if selection != Selection::Withheld {
        atlas.change(&mut project, Change::Forget);
    }
    waits::restart(&mut project, &dir.0, &other.0, 0);
    let listed = call(&mut project.peer, json!({"op":"waits"}));
    let saved = &listed["waits"][0];
    assert_eq!(saved["wait"], wait["wait"]);
    if matches!(selection, Selection::Answer | Selection::Detail) {
        assert_eq!(saved["held"], "goal-note", "{saved}");
        assert!(saved["note"].is_null());
        assert!(!saved.to_string().contains(PART));
    } else {
        assert_eq!(saved["note"], plan, "{saved}");
        assert!(saved["held"].is_null());
    }
}

#[test]
fn goal_handoff_boundary_a_plan_uses_the_answer_returned_by_the_history_page() {
    plan_from_page(Selection::Answer);
}

#[test]
fn goal_handoff_boundary_a_plan_uses_the_detail_returned_from_an_ordinary_project_thread() {
    plan_from_page(Selection::Detail);
}

#[test]
fn goal_handoff_boundary_a_plan_ignores_turns_excluded_by_the_history_cursor() {
    plan_from_page(Selection::Opening);
}

#[test]
fn goal_handoff_boundary_a_plan_ignores_an_answer_beyond_the_last_character() {
    plan_from_page(Selection::PastEnd);
}

#[test]
fn goal_handoff_boundary_a_plan_ignores_a_withheld_history_answer() {
    plan_from_page(Selection::Withheld);
}
