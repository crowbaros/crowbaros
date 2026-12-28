use super::*;

const LATER: &str = "The appendix lists the ferry timetable.";

#[derive(Clone, Copy, Debug)]
enum Changed {
    Neither,
    Original,
    Later,
}

#[derive(Debug, PartialEq, Eq)]
struct Visible {
    child_input: bool,
    report: bool,
    result_after_restart: bool,
    wait_plan: bool,
    plan_after_restart: bool,
}

fn read(tree: &Tree, thread: &str, turn: u64, source: &(String, u64)) {
    tree.store
        .remember_goal_notes(thread, turn, std::slice::from_ref(source))
        .unwrap();
}

fn snapshot(inherited: bool, changed: Changed) {
    let (mut tree, _, [goal, _]) = setup("goal-snapshot");
    let first = fact(&tree, MARKER, 4);
    let later = fact(&tree, LATER, 5);
    let source = start(&tree, &message(&goal, 1, "read")).unwrap();
    let source = if inherited {
        let tasks = tree.give("book", &["writer"]);
        tree.end("book", &TurnState::Done);
        read(&tree, "writer", 1, &first);
        tree.store.append_answer("writer", 1, MARKER, 15).unwrap();
        tree.end("writer", &TurnState::Done);
        let (turn, returned) = tree.deliver("book").unwrap();
        assert_eq!(returned, tasks);
        assert!(tree.store.note_reader("book", turn).unwrap().is_some());
        turn
    } else {
        read(&tree, "book", source, &first);
        source
    };
    let mut request = tree.request("book", 1, &TaskReport::Group);
    request.assignments[0].brief = MARKER.into();
    request.assignments[0].access = Some(DelegateAccess::Parent);
    let (receipt, tasks) = tree
        .store
        .begin_group(
            &request,
            &folder(),
            &[ordinary("reader", "full-access")],
            admission(true, 24),
        )
        .unwrap();
    let task = &tasks[0].id;
    let planned = planned_wait(MARKER);
    tree.store.insert_wait_on(&planned, Some(source), &[]).unwrap();
    read(&tree, "book", source, &later);
    read(&tree, "book", source, &first);
    assert_eq!(tree.store.prior_group(&request).unwrap(), Some((receipt.clone(), true)));
    tree.end("book", &TurnState::Done);
    let ready = reader_return(&tree, 1, MARKER);
    assert_eq!(
        tree.store.group_results(&ready, &[]).unwrap()[0].answer.as_deref(),
        Some(MARKER)
    );
    assert!(tree.store.wait_plan_visible("book", &planned.id, &[]).unwrap());
    match changed {
        Changed::Neither => {}
        Changed::Original => tree.store.forget_note("p-book", &first.0, first.1).unwrap(),
        Changed::Later => tree.store.forget_note("p-book", &later.0, later.1).unwrap(),
    }
    let child_input = tree.store.goal_inputs_visible("reader", 1, &[]).unwrap();
    let report = tree.store.group_results(&ready, &[]).unwrap();
    let wait_plan = tree.store.wait_plan_visible("book", &planned.id, &[]).unwrap();
    tree.reopen();
    assert_eq!(tree.store.prior_group(&request).unwrap(), Some((receipt, true)));
    let page = TaskResultPage {
        task: task.clone(),
        offset: 0,
    };
    let result = tree.store.task_result("book", &page, &[]).unwrap().unwrap();
    let saved = tree.store.wait(&planned.id).unwrap().unwrap();
    let visible = !matches!(changed, Changed::Original);
    assert_eq!(
        Visible {
            child_input,
            report: report[0].answer.as_deref() == Some(MARKER),
            result_after_restart: result.answer.as_deref() == Some(MARKER),
            wait_plan,
            plan_after_restart: saved.spec.contains(MARKER),
        },
        Visible {
            child_input: visible,
            report: visible,
            result_after_restart: visible,
            wait_plan: visible,
            plan_after_restart: visible,
        },
        "{changed:?}, inherited={inherited}"
    );
    assert_eq!(tree.store.wait_plan_visible("book", &planned.id, &[]).unwrap(), visible);
    assert_eq!(
        tree.text("SELECT spec FROM waits WHERE id=?1", &planned.id)
            .contains(MARKER),
        visible
    );
    for row in [&report[0], &result] {
        assert_eq!(&row.task.id, task);
        if !visible {
            withheld(row, task, MARKER);
        }
    }
    tree.close();
}

#[test]
fn goal_handoff_boundary_current_inputs_keep_the_accepted_brief_report_receipt_and_wait() {
    for inherited in [false, true] {
        snapshot(inherited, Changed::Neither);
    }
}

#[test]
fn goal_handoff_boundary_losing_the_original_input_withholds_text_and_preserves_the_receipt() {
    for inherited in [false, true] {
        snapshot(inherited, Changed::Original);
    }
}

#[test]
fn goal_handoff_boundary_a_later_lookup_does_not_change_a_brief_report_receipt_or_wait() {
    snapshot(false, Changed::Later);
}

#[test]
fn goal_handoff_boundary_a_later_lookup_does_not_change_work_based_on_an_inherited_answer() {
    snapshot(true, Changed::Later);
}

#[test]
fn goal_handoff_boundary_a_wait_written_before_any_lookup_does_not_acquire_a_later_note() {
    let (mut tree, _, [goal, _]) = setup("goal-ordinary-plan");
    let note = fact(&tree, MARKER, 4);
    let source = start(&tree, &message(&goal, 1, "plan")).unwrap();
    let text = "Return to the index.";
    let plan = planned_wait(text);
    tree.store.insert_wait_on(&plan, Some(source), &[]).unwrap();
    read(&tree, "book", source, &note);
    tree.end("book", &TurnState::Done);
    tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    tree.reopen();
    let saved = tree.store.wait(&plan.id).unwrap().unwrap();
    assert!(tree.store.wait_plan_visible("book", &saved.id, &[]).unwrap());
    assert!(saved.spec.contains(text));
    let turn = tree.store.begin_wait_turn(&saved, text, 34).unwrap();
    assert!(tree.store.goal_inputs_visible("book", turn, &[]).unwrap());
    assert!(tree.store.note_reader("book", turn).unwrap().is_none());
    tree.close();
}

#[test]
fn goal_handoff_admission_a_brief_lost_after_planning_cannot_allocate_the_waiting_child() {
    let (tree, _, [goal, _]) = setup("goal-brief-admission");
    let note = fact(&tree, MARKER, 4);
    let turn = start(&tree, &message(&goal, 1, "read")).unwrap();
    read(&tree, "book", turn, &note);
    let tasks = tree
        .try_give_in_order("book", &["first", "later"], &[&[], &[1]], &TaskReport::Group)
        .unwrap();
    tree.end("first", &TurnState::Done);
    let waiting = tree.store.due_task(&tasks[1]).unwrap().unwrap();
    let wake = GoalWake::Assignment {
        group: &waiting.task.group,
        task: &waiting.task.id,
    };
    assert_eq!(
        tree.store.poll_goal_wake("book", wake, &["book"]).unwrap(),
        Poll::Ready(Some("goal-note"))
    );
    assert_eq!(tree.store.poll_goal_wake("book", wake, &[]).unwrap(), Poll::Ready(None));
    tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    let result = tree
        .store
        .begin_waiting(&tasks[1], &ordinary("later", "full-access"), 24, PROJECT_LIMIT);
    assert!(result.is_err_and(|reason| reason.contains("note")));
    assert!(tree.store.thread_meta("later").unwrap().is_none());
    assert_eq!(tree.state(&tasks[1]), "starting");
    tree.close();
}

#[test]
fn goal_handoff_boundary_only_plans_accepted_after_the_lost_input_lose_their_saved_and_returned_text() {
    for lost in 0..3 {
        let (mut tree, _, [goal, _]) = setup("goal-wait-snapshots");
        let notes = [
            fact(&tree, MARKER, 4),
            fact(&tree, LATER, 5),
            fact(&tree, "The ferry leaves at noon.", 6),
        ];
        let turn = start(&tree, &message(&goal, 1, "plan")).unwrap();
        let mut plans = Vec::new();
        for count in 0..=notes.len() {
            if count > 0 {
                read(&tree, "book", turn, &notes[count - 1]);
                read(&tree, "book", turn, &notes[0]);
            }
            let text = format!("Return to section {count}.");
            let mut plan = planned_wait(&text);
            plan.id = format!("plan-{count}");
            tree.store.insert_wait_on(&plan, Some(turn), &[]).unwrap();
            plans.push((plan, text));
        }
        tree.end("book", &TurnState::Done);
        for (plan, text) in &plans {
            let returned = tree.store.begin_wait_turn(plan, text, 23).unwrap();
            read(&tree, "book", returned, &notes[lost]);
            tree.end("book", &TurnState::Done);
        }
        let (id, revision) = &notes[lost];
        tree.store.forget_note("p-book", id, *revision).unwrap();
        tree.reopen();
        for (count, (plan, text)) in plans.iter().enumerate() {
            let expected = count <= lost;
            let saved = tree.text("SELECT spec FROM waits WHERE id=?1", &plan.id);
            let returned = tree.text(
                "SELECT coalesce(wake_note,'') FROM goal_turns WHERE wake_wait=?1",
                &plan.id,
            );
            assert_eq!(saved.contains(text), expected, "saved {count}, lost {lost}");
            assert_eq!(returned == *text, expected, "returned {count}, lost {lost}");
            assert_eq!(tree.store.wait_plan_visible("book", &plan.id, &[]).unwrap(), expected);
        }
        tree.close();
    }
}

#[test]
fn goal_handoff_delivery_an_empty_answer_does_not_bind_its_lookup_to_the_report() {
    let (tree, _, [goal, _]) = setup("goal-empty-report");
    let note = fact(&tree, MARKER, 4);
    start(&tree, &message(&goal, 1, "check")).unwrap();
    let tasks = tree.give("book", &["reader"]);
    tree.end("book", &TurnState::Done);
    read(&tree, "reader", 1, &note);
    let result = finish_reader(&tree, "");
    assert!(tree.store.note_reader("reader", 1).unwrap().is_some());
    assert!(result.note_input.is_none());
    assert!(result.partial.is_none() && result.note.is_none());
    let (turn, returned) = tree.deliver("book").unwrap();
    assert_eq!(returned, tasks);
    tree.store.forget_note("p-book", &note.0, note.1).unwrap();
    assert!(tree.store.note_reader("book", turn).unwrap().is_none());
    assert!(tree.store.goal_inputs_visible("book", turn, &[]).unwrap());
    assert_eq!(result.answer.as_deref(), Some(""));
    tree.close();
}

#[test]
fn goal_handoff_delivery_a_partial_group_distinguishes_empty_and_withheld_answers() {
    let (tree, _, [goal, _]) = setup("goal-empty-progress");
    let note = fact(&tree, MARKER, 4);
    start(&tree, &message(&goal, 1, "check")).unwrap();
    let tasks = tree
        .try_give("book", &["empty", "reader", "pending"], &TaskReport::Group)
        .unwrap();
    tree.end("book", &TurnState::Done);
    tree.end("empty", &TurnState::Done);
    read(&tree, "reader", 1, &note);
    tree.store.append_answer("reader", 1, MARKER, 15).unwrap();
    tree.end("reader", &TurnState::Done);
    let progress = tree.store.task_progress("book", "/tmp").unwrap();
    assert_eq!(progress.len(), 3);
    assert_eq!(progress[0].result.task.id, tasks[0]);
    assert_eq!(progress[0].result.answer.as_deref(), Some(""));
    assert_eq!(progress[1].result.task.id, tasks[1]);
    assert!(progress[1].result.answer.is_none());
    assert!(progress[2].result.task.ended.is_none());
    assert!(!serde_json::to_string(&progress).unwrap().contains(MARKER));
    tree.close();
}
