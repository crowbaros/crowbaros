use super::*;
use crowbar_protocol::lever::{
    ActState, GoalAttention, GoalDestination, GoalLink, NoteDraft, NoteKind, OpenGoalSource, RequestLink, order_goals,
};

fn pending(thread: &str, turn: u64, id: &str, share: bool) -> RequestLink {
    RequestLink {
        thread: thread.into(),
        turn,
        request: id.into(),
        share,
    }
}

fn source(query: &ProjectGoals, goal: &str, link: GoalLink) -> OpenGoalSource {
    OpenGoalSource {
        version: GOAL_VERSION,
        project: query.project.clone(),
        thread: query.thread.clone(),
        goal: goal.into(),
        revision: 1,
        request: 2,
        link,
    }
}

fn waiting(link: RequestLink) -> crate::store::GoalRequest<'static> {
    crate::store::GoalRequest {
        link,
        helper: None,
        target: None,
    }
}

#[test]
fn goal_status_matches_a_pending_proposal_to_one_goal_before_an_assignment_exists() {
    let (tree, query, [first, other]) = setup("goal-status-proposal");
    let mut send = message(&first, 1, "two");
    send.goal = None;
    let turn = start(&tree, &send).unwrap();
    let target = GoalWork {
        goal: other.clone(),
        expected_revision: 1,
    };
    let request = pending("book", turn, "give", false);
    let decision = |link| crate::store::GoalRequest {
        link,
        helper: None,
        target: Some(&target),
    };
    let entries = [
        decision(request.clone()),
        decision(request.clone()),
        decision(pending("book", turn, "share", true)),
        decision(pending("book", 1, "ended", false)),
        decision(pending("top", turn, "other", false)),
        crate::store::GoalRequest {
            helper: Some("helper"),
            ..decision(pending("book", turn, "helper", false))
        },
    ];
    let page = tree.store.read_project_goals(&query, false, &entries, &[]).unwrap();
    assert_eq!(page.status[&other].kind, GoalAttention::Decision);
    assert_eq!(page.status[&other].requests, std::slice::from_ref(&request));
    assert!(page.status[&first].requests.is_empty());
    let visit = source(&query, &other, GoalLink::for_request(&request));
    assert!(tree.store.goal_source_available(&visit, &entries, &[]).unwrap());
    assert!(!tree.store.goal_source_available(&visit, &entries, &["book"]).unwrap());
    assert!(!tree.store.goal_source_available(&visit, &[], &[]).unwrap());
    let wrong = source(&query, &first, GoalLink::for_request(&request));
    assert!(!tree.store.goal_source_available(&wrong, &entries, &[]).unwrap());
    tree.store
        .change_goal(&stop(&query, &other, 1), false, GoalActor::Drawer, 25)
        .unwrap();
    resume(&tree, &query, &other, 2);
    let page = tree.store.read_project_goals(&query, false, &entries, &[]).unwrap();
    assert!(page.status[&other].requests.is_empty());
    assert!(!tree.store.goal_source_available(&visit, &entries, &[]).unwrap());
    tree.close();
}

#[test]
fn goal_status_groups_both_children_once_ahead_of_finished_goals_on_earlier_pages() {
    let tree = Tree::new("goal-status-pages");
    let mut query = conversation(&tree.store, "book", MESSAGE);
    let mut finished = Vec::new();
    for index in 0..66 {
        let create = request(&query, index * 2, add("Review the map"));
        let saved = tree
            .store
            .change_goal(&create, true, GoalActor::Drawer, 3)
            .unwrap()
            .0
            .goal;
        let finish = request(
            &query,
            index * 2 + 1,
            GoalChange::Finish {
                goal: saved.goal,
                expected_revision: 1,
            },
        );
        finished.push(
            tree.store
                .change_goal(&finish, true, GoalActor::Terminal, 4)
                .unwrap()
                .0
                .goal,
        );
    }
    let create = request(&query, 132, add(&"a".repeat(MAX_GOAL_BYTES)));
    let goal = tree
        .store
        .change_goal(&create, true, GoalActor::Drawer, 5)
        .unwrap()
        .0
        .goal
        .goal;
    start(&tree, &message(&goal, 1, "one")).unwrap();
    let a = tree.give("book", &["atlas"]).remove(0);
    let b = tree.give("book", &["index"]).remove(0);
    let left = pending("atlas", 1, "permission", false);
    let right = pending("index", 1, "permission", true);
    let mut pending = vec![
        waiting(left.clone()),
        waiting(right.clone()),
        waiting(left.clone()),
        waiting(pending("book", 1, "unbound", false)),
        crate::store::GoalRequest {
            helper: Some("no-owner"),
            ..waiting(pending("book", 2, "unmatched", false))
        },
        waiting(pending("top", 1, "independent", false)),
    ];
    let mut goals = Vec::new();
    let mut status = std::collections::BTreeMap::new();
    let mut pages = 0;
    loop {
        let page = tree.store.read_project_goals(&query, false, &pending, &[]).unwrap();
        pages += 1;
        assert_eq!(page.status.len(), page.goals.len());
        pending.reverse();
        let reversed = tree.store.read_project_goals(&query, false, &pending, &[]).unwrap();
        assert_eq!(page, reversed);
        goals.extend(page.goals);
        status.extend(page.status);
        if page.next.is_none() {
            break;
        }
        query.after = page.next;
    }
    assert_eq!(pages, 3);
    order_goals(&mut goals, &status);
    assert_eq!(goals[0].goal, goal);
    assert_eq!(&goals[1..], finished);
    assert!(finished.iter().all(|g| status[&g.goal].kind == GoalAttention::Finished));
    let row = &status[&goal];
    assert_eq!(row.kind, GoalAttention::Decision);
    assert_eq!(row.requests, [left.clone(), right.clone()]);
    assert_eq!(row.tasks.len(), 2);
    assert_ne!(row.tasks[0].group, row.tasks[1].group);
    for id in [&a, &b] {
        let task = row.tasks.iter().find(|task| task.id == *id).unwrap();
        assert_eq!(task.child, Some(tree.child(id)));
        assert_eq!(task.group, tree.summary(id).group);
    }
    let visit = source(&query, &goal, GoalLink::for_request(&left));
    assert!(tree.store.goal_source_available(&visit, &pending, &[]).unwrap());
    assert!(!tree.store.goal_source_available(&visit, &[], &[]).unwrap());
    assert!(!tree.store.goal_source_available(&visit, &pending, &["atlas"]).unwrap());
    let visit = source(
        &query,
        &goal,
        GoalLink {
            thread: "atlas".into(),
            turn: 1,
            target: GoalDestination::Task { id: a.clone() },
        },
    );
    assert!(tree.store.goal_source_available(&visit, &pending, &[]).unwrap());
    for state in ["pending", "unavailable"] {
        tree.store
            .conn
            .execute("UPDATE threads SET project_state=?1 WHERE id='atlas'", [state])
            .unwrap();
        assert!(!tree.store.goal_source_available(&visit, &pending, &[]).unwrap());
        let hidden = tree.store.read_project_goals(&query, false, &pending, &[]).unwrap();
        assert_eq!(hidden.status[&goal].requests, std::slice::from_ref(&right));
    }
    tree.store
        .conn
        .execute("UPDATE threads SET project_state='chosen' WHERE id='atlas'", [])
        .unwrap();
    assert!(tree.store.goal_source_available(&visit, &pending, &[]).unwrap());
    assert!(!tree.store.promote("atlas", &a).unwrap().is_empty());
    assert!(!tree.store.goal_source_available(&visit, &pending, &[]).unwrap());
    let fresh = tree.store.read_project_goals(&query, false, &pending, &[]).unwrap();
    assert_eq!(fresh.status[&goal].requests, [right]);
    assert_eq!(fresh.status[&goal].tasks.len(), 1);
    assert_eq!(fresh.status[&goal].tasks[0].id, b);
    tree.close();
}

#[test]
fn goal_status_saves_only_bounded_evidence_and_opens_it_by_owner_turn_and_identity() {
    let (mut tree, query, [first, second]) = setup("goal-status-read");
    let initial = tree.store.project_goals(&query, true).unwrap();
    assert!(
        initial
            .status
            .values()
            .all(|s| s.kind == GoalAttention::Waiting && s.result.is_none())
    );
    let turn = start(&tree, &message(&first, 1, "check")).unwrap();
    let (_, check) = tree
        .store
        .upsert_act(
            &ActPatch {
                thread_id: "book",
                turn_number: turn,
                harness_call_id: "tests",
                is_new: true,
                kind: Some("command"),
                title: Some("cargo test --offline"),
                state: Some(&ActState::Failed),
                detail: Some("Not part of the preview"),
                replace_detail: false,
            },
            7,
        )
        .unwrap();
    let answer = format!("Index prepared.\n{} Not part of the preview", "地".repeat(2048));
    tree.store.append_answer("book", turn, &answer, 9).unwrap();
    tree.end("book", &TurnState::Done);
    tree.store
        .conn
        .execute(
            r#"INSERT INTO turn_changes(turn_id,project,files,file_count,incomplete,base,compared_at)
         SELECT id,'p-book','[{"path":"index.txt","kind":"modified","detail":"text"}]',1,0,'/tmp',21
         FROM turns WHERE thread_id='book' AND turn_number=?1"#,
            [turn as i64],
        )
        .unwrap();
    let active = start(&tree, &message(&second, 1, "other")).unwrap();
    let page = tree.store.project_goals(&query, false).unwrap();
    let row = &page.status[&first];
    assert_eq!(row.kind, GoalAttention::Review);
    assert_eq!(row.check.as_ref().unwrap().id, check.id);
    assert_eq!(row.check.as_ref().unwrap().state, ActState::Failed);
    assert_eq!(row.changes.as_ref().unwrap().files, 1);
    assert_eq!(row.result.as_ref().unwrap().turn, turn);
    assert!(row.result.as_ref().unwrap().summary().starts_with("Index prepared. 地"));
    assert!(row.result.as_ref().unwrap().summary().ends_with('…'));
    let wire = serde_json::to_string(row).unwrap();
    assert!(!wire.contains("Not part of the preview") && !wire.contains("index.txt") && !wire.contains("cargo test"));
    assert_eq!(page.status[&second].kind, GoalAttention::Underway);
    assert_eq!(page.goals[0].state, GoalState::Open);
    for target in [
        GoalDestination::Result { reply: true },
        GoalDestination::Changes,
        GoalDestination::Check { id: check.id.clone() },
    ] {
        let mut link = source(
            &query,
            &first,
            GoalLink {
                thread: "book".into(),
                turn,
                target,
            },
        );
        assert!(tree.store.goal_source_available(&link, &[], &[]).unwrap());
        link.goal.clone_from(&second);
        assert!(!tree.store.goal_source_available(&link, &[], &[]).unwrap());
        link.goal.clone_from(&first);
        link.link.turn = active;
        assert!(!tree.store.goal_source_available(&link, &[], &[]).unwrap());
    }
    tree.end("book", &TurnState::Interrupted);
    let settled = tree.store.project_goals(&query, true).unwrap();
    assert_eq!(settled.status[&second].kind, GoalAttention::Waiting);
    assert!(settled.status[&second].next.contains("interrupted"));
    tree.reopen();
    assert_eq!(tree.store.project_goals(&query, true).unwrap().status, settled.status);
    tree.store.conn.execute("DELETE FROM turn_changes", []).unwrap();
    let lost = source(
        &query,
        &first,
        GoalLink {
            thread: "book".into(),
            turn,
            target: GoalDestination::Changes,
        },
    );
    assert!(!tree.store.goal_source_available(&lost, &[], &[]).unwrap());
    assert!(
        tree.store.project_goals(&query, true).unwrap().status[&first]
            .changes
            .is_none()
    );
    tree.close();
}

fn command(tree: &Tree, thread: &str, turn: u64, title: &str, state: ActState, detail: &str) -> String {
    tree.store
        .upsert_act(
            &ActPatch {
                thread_id: thread,
                turn_number: turn,
                harness_call_id: title,
                is_new: true,
                kind: Some("command"),
                title: Some(title),
                state: Some(&state),
                detail: Some(detail),
                replace_detail: false,
            },
            7,
        )
        .unwrap()
        .1
        .id
}

#[test]
fn goal_status_unfinished_foreground_checks_follow_their_ended_turn_after_restart() {
    for end in [
        TurnState::Interrupted,
        TurnState::Stopped,
        TurnState::Failed,
        TurnState::Done,
    ] {
        for state in [ActState::Working, ActState::Pending] {
            let (mut tree, query, [goal, _]) = setup("goal-check-ended");
            let turn = start(&tree, &message(&goal, 1, "check")).unwrap();
            let id = command(&tree, "book", turn, "cargo test", state.clone(), "");
            let before = tree.store.project_goals(&query, false).unwrap();
            assert_eq!(before.status[&goal].check.as_ref().unwrap().state, state);
            tree.end("book", &end);
            tree.reopen();
            let after = tree.store.project_goals(&query, true).unwrap();
            let check = after.status[&goal].check.as_ref().unwrap();
            assert_eq!(check.id, id);
            assert!(!matches!(
                check.state,
                ActState::Working | ActState::Pending | ActState::Done
            ));
            assert_eq!(check.state == ActState::Stopped, end == TurnState::Stopped);
            tree.close();
        }
    }
}

#[test]
fn goal_status_returns_the_last_answer_when_two_children_finish_in_the_same_second() {
    for [first, last] in [["atlas", "index"], ["index", "atlas"]] {
        let (mut tree, query, [goal, _]) = setup("goal-result-order");
        start(&tree, &message(&goal, 1, "check")).unwrap();
        tree.give("book", &["atlas", "index"]);
        tree.end("book", &TurnState::Done);
        for child in [first, last] {
            tree.store.append_answer(child, 1, child, 20).unwrap();
            tree.end(child, &TurnState::Done);
            let page = tree.store.project_goals(&query, false).unwrap();
            let result = page.status[&goal].result.as_ref().unwrap();
            assert_eq!(result.thread, child);
            assert_eq!(result.excerpt.as_deref(), Some(child));
        }
        tree.reopen();
        let page = tree.store.project_goals(&query, true).unwrap();
        assert_eq!(page.status[&goal].result.as_ref().unwrap().thread, last);
        tree.close();
    }
}

#[test]
fn goal_status_keeps_a_result_preview_when_another_goal_read_a_note() {
    let (tree, query, [first, second]) = setup("goal-result-note-scope");
    let first_turn = start(&tree, &message(&first, 1, "first")).unwrap();
    tree.store
        .append_answer("book", first_turn, "First result", 20)
        .unwrap();
    tree.end("book", &TurnState::Done);

    let second_turn = start(&tree, &message(&second, 1, "second")).unwrap();
    let note = tree
        .store
        .add_note(
            "p-book",
            NoteDraft {
                kind: NoteKind::Fact,
                text: "A note for the second goal".into(),
                source: None,
            },
            false,
            21,
        )
        .unwrap();
    tree.store
        .remember_goal_notes("book", second_turn, &[(note.id, note.revision)])
        .unwrap();
    tree.store
        .append_answer("book", second_turn, "Second result", 22)
        .unwrap();
    tree.end("book", &TurnState::Done);

    let page = tree.store.project_goals(&query, false).unwrap();
    assert_eq!(
        page.status[&first].result.as_ref().unwrap().excerpt.as_deref(),
        Some("First result")
    );
    tree.close();
}

#[test]
fn goal_status_the_latest_test_is_the_last_command_across_children_in_either_order() {
    for order in [["left", "right"], ["right", "left"]] {
        let (mut tree, query, [goal, _]) = setup("goal-check-order");
        start(&tree, &message(&goal, 1, "check")).unwrap();
        tree.give("book", &["left", "right"]);
        command(&tree, order[0], 1, "cargo test", ActState::Done, "");
        let last = command(&tree, order[1], 1, "cargo test", ActState::Failed, "");
        for number in 0..80 {
            command(&tree, order[0], 1, &format!("echo {number}"), ActState::Done, "");
        }
        let shown = tree.store.project_goals(&query, false).unwrap();
        assert_eq!(shown.status[&goal].check.as_ref().unwrap().id, last);
        tree.reopen();
        let fresh = tree.store.project_goals(&query, false).unwrap();
        assert_eq!(fresh.status[&goal].check.as_ref().unwrap().id, last);
        tree.close();
    }
}

#[test]
fn goal_status_a_check_with_a_description_keeps_its_command_and_output_private() {
    let (tree, query, [goal, _]) = setup("goal-check-description");
    let turn = start(&tree, &message(&goal, 1, "check")).unwrap();
    let act = crate::claude::format::format_tool_call(
        "Bash",
        &serde_json::json!({"command":"cargo test private_filter","description":"Check the draft"}),
        std::path::Path::new("/work"),
        None,
    );
    let id = command(
        &tree,
        "book",
        turn,
        &act.title,
        ActState::Working,
        act.detail.as_deref().unwrap(),
    );
    let state = ActState::Failed;
    tree.store
        .upsert_act(
            &ActPatch {
                thread_id: "book",
                turn_number: turn,
                harness_call_id: &act.title,
                is_new: false,
                kind: None,
                title: None,
                state: Some(&state),
                detail: Some("Sample output"),
                replace_detail: true,
            },
            8,
        )
        .unwrap();
    command(
        &tree,
        "book",
        turn,
        "Show a sample",
        ActState::Done,
        "pytest private_filter",
    );
    let page = tree.store.project_goals(&query, false).unwrap();
    let check = page.status[&goal].check.as_ref().unwrap();
    assert_eq!(check.id, id);
    assert_eq!(check.state, ActState::Failed);
    assert!(act.title.contains("Check the draft") && !act.title.contains("private_filter"));
    let wire = serde_json::to_string(&page.status[&goal]).unwrap();
    assert!(!wire.contains("private_filter") && !wire.contains("Sample output"));
    tree.close();
}

#[test]
fn goal_status_an_answer_outside_the_preview_still_opens_the_reply() {
    let (tree, query, [goal, _]) = setup("goal-check-answer");
    let turn = start(&tree, &message(&goal, 1, "answer")).unwrap();
    tree.store
        .append_answer("book", turn, &format!("{}The last page.", " ".repeat(512)), 8)
        .unwrap();
    tree.end("book", &TurnState::Done);
    let page = tree.store.project_goals(&query, true).unwrap();
    let row = &page.status[&goal];
    assert_eq!(row.kind, GoalAttention::Review);
    let result = row.result.as_ref().unwrap();
    assert_ne!(result.summary(), "No answer saved");
    let visit = source(
        &query,
        &goal,
        GoalLink {
            thread: "book".into(),
            turn,
            target: GoalDestination::Result { reply: true },
        },
    );
    assert!(tree.store.goal_source_available(&visit, &[], &[]).unwrap());
    tree.close();
}

#[test]
fn goal_status_keeps_the_receipt_without_offering_unavailable_assignment_links() {
    let (tree, mut query, [goal, _]) = setup("goal-route-access");
    start(&tree, &message(&goal, 1, "check")).unwrap();
    let task = tree.give("book", &["t-index"]).remove(0);
    tree.store.prompt_sent("t-index", 1).unwrap();
    tree.end("t-index", &TurnState::Done);
    tree.end("book", &TurnState::Done);
    for history in [false, true] {
        query.goal = history.then(|| goal.clone());
        for (archived, state, excluded, available) in [
            (false, "chosen", false, true),
            (false, "pending", false, false),
            (false, "unavailable", false, false),
            (true, "chosen", false, false),
            (false, "chosen", true, false),
            (false, "matched", false, true),
        ] {
            tree.store
                .conn
                .execute(
                    "UPDATE threads SET archived=?1,project_state=?2 WHERE id='t-index'",
                    rusqlite::params![archived, state],
                )
                .unwrap();
            let unavailable = if excluded { &["t-index"][..] } else { &[] };
            let page = tree.store.read_project_goals(&query, true, &[], unavailable).unwrap();
            let record = page.goals.iter().find(|g| g.goal == goal).unwrap();
            let route = &record.routes[0];
            assert!(route.sent);
            assert_eq!(route.task.as_deref(), Some(task.as_str()));
            assert_eq!(route.link().is_some(), available);
            assert_eq!(route.label().contains("Unavailable"), !available);
            let link = GoalLink {
                thread: "t-index".into(),
                turn: 1,
                target: GoalDestination::Route { index: 0, history },
            };
            assert_eq!(link.available("book", record, None), available);
            assert_eq!(
                tree.store
                    .goal_source_available(&source(&query, &goal, link), &[], unavailable)
                    .unwrap(),
                available
            );
        }
    }
    tree.close();
}

#[test]
fn goal_status_rechecks_the_destination_of_each_current_and_historical_route() {
    let (tree, query, [goal, sibling]) = setup("goal-visit-route");
    let direct = start(&tree, &message(&goal, 1, "first")).unwrap();
    tree.give("book", &["index"]);
    tree.store.prompt_sent("index", 1).unwrap();
    tree.end("index", &TurnState::Done);
    tree.end("book", &TurnState::Done);
    let mut sending = message(&goal, 1, "later");
    sending.goal = None;
    let later = start(&tree, &sending).unwrap();
    let change = request(
        &query,
        30,
        GoalChange::Correct {
            goal: goal.clone(),
            expected_revision: 1,
            text: "Read the index only".into(),
            done_when: None,
            stop_when: None,
        },
    );
    tree.store.route_goal(&change, later, 25).unwrap();
    let can_visit = |revision, owner: &str, thread: &str, turn, target, unavailable: &[&str]| {
        let mut visit = source(
            &query,
            owner,
            GoalLink {
                thread: thread.into(),
                turn,
                target,
            },
        );
        visit.revision = revision;
        tree.store.goal_source_available(&visit, &[], unavailable).unwrap()
    };
    for revision in [1, 2] {
        for history in [false, true] {
            for (index, thread, turn) in [(0, "index", 1), (1, "book", direct)] {
                let route = GoalDestination::Route { index, history };
                let correct_page = (revision == 1) == history;
                assert_eq!(
                    can_visit(revision, &goal, thread, turn, route.clone(), &[]),
                    correct_page
                );
                assert!(!can_visit(revision, &goal, thread, turn, route.clone(), &[thread]));
                assert!(!can_visit(revision, &sibling, thread, turn, route.clone(), &[]));
                assert!(!can_visit(revision, &goal, thread, turn + 1, route.clone(), &[]));
                assert!(!can_visit(
                    revision,
                    &goal,
                    thread,
                    turn,
                    GoalDestination::Route {
                        index: 1 - index,
                        history
                    },
                    &[]
                ));
            }
        }
        assert_eq!(
            can_visit(revision, &goal, "book", later, GoalDestination::Instruction, &[]),
            revision == 2
        );
        assert!(!can_visit(
            revision,
            &goal,
            "book",
            direct,
            GoalDestination::Instruction,
            &[]
        ));
    }
    tree.close();
}

#[test]
fn goal_status_independence_applies_to_the_whole_branch_even_in_closed_history() {
    let (tree, query, [goal, _]) = setup("goal-status-grandchild");
    start(&tree, &message(&goal, 1, "first")).unwrap();
    let task = tree.give("book", &["branch"]).remove(0);
    tree.give("branch", &["leaf"]);
    let id = command(&tree, "leaf", 1, "cargo test", ActState::Done, "");
    tree.store
        .change_goal(&stop(&query, &goal, 1), false, GoalActor::Terminal, 15)
        .unwrap();
    tree.end("leaf", &TurnState::Stopped);
    tree.end("branch", &TurnState::Stopped);
    tree.end("book", &TurnState::Stopped);
    let mut visit = source(
        &query,
        &goal,
        GoalLink {
            thread: "leaf".into(),
            turn: 1,
            target: GoalDestination::Check { id },
        },
    );
    visit.revision = 2;
    assert!(tree.store.goal_source_available(&visit, &[], &[]).unwrap());
    assert!(!tree.store.promote("branch", &task).unwrap().is_empty());
    assert!(!tree.store.goal_source_available(&visit, &[], &[]).unwrap());
    for rev in [2, 3] {
        if rev == 3 {
            resume(&tree, &query, &goal, 2);
        }
        let page = tree.store.project_goals(&query, true).unwrap();
        assert!(page.status[&goal].check.is_none());
        assert!(page.status[&goal].result.as_ref().is_none_or(|r| r.thread == "book"));
    }
    tree.close();
}

#[test]
fn goal_status_waits_are_named_and_held_work_never_becomes_a_new_decision() {
    let (tree, query, [first, second]) = setup("goal-status-waits");
    let turn = start(&tree, &message(&first, 1, "one")).unwrap();
    let wait = wait(&tree, "book", "notify");
    tree.store.append_answer("book", turn, "Check ready.", 12).unwrap();
    tree.end("book", &TurnState::Done);
    let page = tree.store.project_goals(&query, false).unwrap();
    let row = &page.status[&first];
    assert_eq!(row.kind, GoalAttention::Waiting);
    assert!(row.next.contains(&wait.what));
    assert_eq!(row.wait.as_ref().unwrap().id, wait.id);
    let request = pending("book", turn, "old", false);
    let pending = [waiting(request.clone())];
    let visit = source(&query, &first, GoalLink::for_request(&request));
    tree.store
        .change_goal(&stop(&query, &first, 1), false, GoalActor::Drawer, 25)
        .unwrap();
    let page = tree.store.read_project_goals(&query, false, &pending, &[]).unwrap();
    assert_eq!(page.status[&first].kind, GoalAttention::Stopped);
    assert_eq!(page.status[&first].result.as_ref().unwrap().summary(), "Check ready.");
    assert!(page.status[&first].requests.is_empty());
    assert!(!tree.store.goal_source_available(&visit, &pending, &[]).unwrap());
    resume(&tree, &query, &first, 2);
    start(&tree, &message(&second, 1, "two")).unwrap();
    let page = tree.store.read_project_goals(&query, false, &pending, &[]).unwrap();
    let row = &page.status[&first];
    assert_eq!(row.kind, GoalAttention::Waiting);
    assert!(row.requests.is_empty() && row.wait.is_none());
    assert_eq!(page.status[&second].kind, GoalAttention::Underway);
    assert_eq!(row.result.as_ref().unwrap().revision, 1);
    tree.close();
}

#[test]
fn goal_status_identifies_each_desktop_ask_without_its_title_or_content() {
    let (tree, query, [first, second]) = setup("goal-status-desktop");
    let turn = start(&tree, &message(&first, 1, "one")).unwrap();
    for id in ["ra-b", "ra-a"] {
        let ask = RootAskRecord {
            id: id.into(),
            thread_id: "book".into(),
            turn,
            request: "Private content".into(),
            title: "Private title".into(),
        };
        tree.store.insert_root_ask(&ask, 11).unwrap();
    }
    let request = pending("book", turn, "choice", false);
    let pending = [waiting(request.clone()), waiting(request)];
    let page = tree.store.read_project_goals(&query, false, &pending, &[]).unwrap();
    let row = &page.status[&first];
    assert_eq!(row.kind, GoalAttention::Decision);
    assert_eq!(row.request_count(), 3);
    assert_eq!(row.desktop_asks[0].id, "ra-a");
    assert_eq!(row.desktop_asks[1].id, "ra-b");
    assert_eq!(page.status[&second].request_count(), 0);
    assert!(!serde_json::to_string(&page).unwrap().contains("Private"));
    let link = GoalLink::for_desktop_ask(&row.desktop_asks[0]);
    assert!(link.request().is_none());
    let visit = source(&query, &first, link);
    assert!(tree.store.goal_source_available(&visit, &[], &[]).unwrap());
    tree.store.forget_root_ask("ra-a").unwrap();
    assert!(!tree.store.goal_source_available(&visit, &[], &[]).unwrap());
    let fresh = tree.store.project_goals(&query, false).unwrap();
    assert_eq!(fresh.status[&first].request_count(), 1);
    assert!(fresh.status[&first].next.contains("desktop"));
    tree.close();
}

#[test]
fn project_capacity_only_live_decisions_follow_a_project_rename_while_answers_save() {
    let (tree, _, [first, _]) = setup("goal-rename-decisions");
    let turn = start(&tree, &message(&first, 1, "one")).unwrap();
    let store = &tree.store;
    let mut questions = ["Check the map", "Check the index"]
        .map(|title| {
            store
                .insert_request(
                    &NewRequest {
                        thread_id: "book",
                        turn_number: turn,
                        act: None,
                        subagent: None,
                        kind: "command",
                        title,
                        detail: None,
                        path: None,
                        answers: &[("once".into(), "Allow once".into())],
                        questions: &[],
                    },
                    10,
                )
                .unwrap()
                .id
        })
        .into_iter();
    for (name, waiting) in [("Atlas", true), ("Gazetteer", true), ("Guide", false)] {
        store.take_list_changes().unwrap();
        store
            .conn
            .execute("UPDATE projects SET name=?1 WHERE id='p-book'", [name])
            .unwrap();
        assert_eq!(store.take_list_changes().unwrap().contains("book"), waiting);
        if let Some(id) = questions.next() {
            store.conn.execute_batch("PRAGMA query_only=ON").unwrap();
            store.request_end_pending(&id);
            store.conn.execute_batch("PRAGMA query_only=OFF").unwrap();
        }
    }
    tree.close();
}

#[test]
fn project_capacity_a_pending_desktop_delete_leaves_only_unanswered_questions_visible() {
    let (mut tree, query, [first, _]) = setup("goal-status-retired");
    let turn = start(&tree, &message(&first, 1, "one")).unwrap();
    let store = &tree.store;
    for id in ["ra-a", "ra-b"] {
        let ask = RootAskRecord {
            id: id.into(),
            thread_id: "book".into(),
            turn,
            request: "Private content".into(),
            title: "Private title".into(),
        };
        store.insert_root_ask(&ask, 11).unwrap();
    }
    tree.end("book", &TurnState::Done);
    let read = || store.project_goals(&query, true).unwrap();
    let before = read();
    let row = &before.status[&first];
    assert_eq!(row.request_count(), 2);
    let link = source(&query, &first, GoalLink::for_desktop_ask(&row.desktop_asks[0]));
    assert!(!before.idle);
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER deny_retirement BEFORE DELETE ON root_asks BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    assert!(store.forget_root_ask("ra-a").is_err());
    assert!(!store.goal_source_available(&link, &[], &[]).unwrap());
    let during = read();
    let row = &during.status[&first];
    assert_eq!(row.request_count(), 1);
    assert_eq!(row.desktop_asks[0].id, "ra-b");
    assert_eq!(store.root_asks().unwrap().len(), 1);
    assert_eq!(store.root_asks().unwrap()[0].id, "ra-b");
    assert!(!during.idle);
    let ids: Vec<_> = store
        .root_asks_to_stop("book")
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert!(store.retire_root_asks("book", &ids).is_err());
    let after = read();
    assert!(after.idle);
    assert_eq!(after.status[&first].request_count(), 0);
    assert!(after.goals.iter().find(|g| g.goal == first).unwrap().scope.is_none());
    assert!(store.root_asks().unwrap().is_empty());
    let finish = request(
        &query,
        3,
        GoalChange::Finish {
            goal: first.clone(),
            expected_revision: 1,
        },
    );
    assert!(store.change_goal(&finish, true, GoalActor::Drawer, 21).is_err());
    store.conn.execute_batch("DROP TRIGGER deny_retirement").unwrap();
    store.change_goal(&finish, true, GoalActor::Drawer, 22).unwrap();
    tree.reopen();
    assert!(tree.store.root_asks().unwrap().is_empty());
    tree.close();
}

#[test]
fn project_capacity_retry_remembers_which_questions_stopped_when_all_writes_were_refused() {
    let (tree, query, [first, _]) = setup("goal-status-marker");
    let turn = start(&tree, &message(&first, 1, "one")).unwrap();
    let store = &tree.store;
    let ask = |id: &str| RootAskRecord {
        id: id.into(),
        thread_id: "book".into(),
        turn,
        request: "Question".into(),
        title: "Check the map".into(),
    };
    store.insert_root_ask(&ask("ra-1"), 11).unwrap();
    store.conn.execute_batch("PRAGMA query_only=ON").unwrap();
    let targets = store.root_asks_to_stop("book").unwrap();
    assert_eq!(targets, [("ra-1".to_owned(), Some(turn))]);
    let ids: Vec<_> = targets.into_iter().map(|(id, _)| id).collect();
    assert!(store.retire_root_asks("book", &ids).is_err());
    assert!(store.root_asks().unwrap().is_empty());
    assert!(store.desktop_decisions().unwrap().is_empty());
    assert_eq!(
        store.project_goals(&query, true).unwrap().status[&first].request_count(),
        0
    );
    store.conn.execute_batch("PRAGMA query_only=OFF").unwrap();
    store.insert_root_ask(&ask("ra-2"), 12).unwrap();
    assert_eq!(store.root_asks().unwrap(), [ask("ra-2")]);
    let decisions = store.desktop_decisions().unwrap();
    assert_eq!(decisions.len(), 1);
    let status = &store.project_goals(&query, true).unwrap().status[&first];
    assert_eq!(status.request_count(), 1);
    assert_eq!(status.desktop_asks[0].id, "ra-2");
    assert_eq!(
        store.root_asks_to_stop("book").unwrap(),
        [("ra-1".to_owned(), None), ("ra-2".to_owned(), Some(turn))]
    );
    store.retire_root_asks("book", &ids).unwrap();
    assert_eq!(store.root_asks().unwrap(), [ask("ra-2")]);
    tree.close();
}

#[test]
fn project_capacity_a_skipped_desktop_delete_cannot_stop_a_goal() {
    skipped_goal_delete("stop");
}

#[test]
fn project_capacity_a_skipped_desktop_delete_cannot_correct_a_goal() {
    skipped_goal_delete("correct");
}

#[test]
fn project_capacity_a_skipped_desktop_delete_cannot_finish_a_goal() {
    skipped_goal_delete("finish");
}

fn skipped_goal_delete(action: &str) {
    let (mut tree, query, [first, other]) = setup(&format!("goal-skip-{action}"));
    let turn = start(&tree, &message(&first, 1, "one")).unwrap();
    let store = &tree.store;
    let ask = RootAskRecord {
        id: "ra-await".into(),
        thread_id: "book".into(),
        turn,
        request: "Question".into(),
        title: "Check the chapter".into(),
    };
    store.insert_root_ask(&ask, 11).unwrap();
    tree.end("book", &TurnState::Done);
    store
        .conn
        .execute_batch("CREATE TRIGGER skip_question BEFORE DELETE ON root_asks BEGIN SELECT RAISE(IGNORE); END;")
        .unwrap();
    let change = match action {
        "stop" => GoalChange::Stop {
            goal: first.clone(),
            expected_revision: 1,
        },
        "correct" => GoalChange::Correct {
            goal: first.clone(),
            expected_revision: 1,
            text: "Check the index".to_owned(),
            done_when: None,
            stop_when: None,
        },
        _ => {
            assert!(store.forget_root_ask(&ask.id).is_err());
            assert!(store.root_asks().unwrap().is_empty());
            GoalChange::Finish {
                goal: first.clone(),
                expected_revision: 1,
            }
        }
    };
    let command = request(&query, 12, change);
    let before = store.project_goals(&query, true).unwrap();
    assert!(
        store.change_goal(&command, true, GoalActor::Terminal, 14).is_err(),
        "{action}"
    );
    let after = store.project_goals(&query, true).unwrap();
    assert_eq!(after, before, "{action}");
    assert_eq!(store.stored_root_ask_threads().unwrap(), ["book"]);
    assert!(after.goals.iter().any(|goal| goal.goal == other && goal.revision == 1));
    store.conn.execute_batch("DROP TRIGGER skip_question").unwrap();
    let (saved, _) = store.change_goal(&command, true, GoalActor::Terminal, 16).unwrap();
    assert_eq!(saved.goal.revision, 2);
    assert!(!saved.replayed);
    assert!(store.stored_root_ask_threads().unwrap().is_empty());
    tree.reopen();
    assert!(tree.store.root_asks().unwrap().is_empty());
    tree.close();
}

#[test]
fn project_capacity_a_failed_archive_keeps_unanswered_desktop_questions() {
    let (mut tree, query, [first, _]) = setup("goal-archive-rollback");
    tree.store
        .conn
        .execute_batch("INSERT INTO project_folders(project,path,identity,main) VALUES('p-book','/tmp','folder',1)")
        .unwrap();
    let turn = start(&tree, &message(&first, 1, "one")).unwrap();
    let store = &tree.store;
    let ask = RootAskRecord {
        id: "ra-archive".into(),
        thread_id: "book".into(),
        turn,
        request: "Private content".into(),
        title: "Private title".into(),
    };
    store.insert_root_ask(&ask, 11).unwrap();
    tree.end("book", &TurnState::Done);
    let scope = store.archive_scope(&query.project).unwrap();
    let finish = request(
        &query,
        3,
        GoalChange::Finish {
            goal: first.clone(),
            expected_revision: 1,
        },
    );
    for raise in ["RAISE(ABORT,'full')", "RAISE(ROLLBACK,'full')", "RAISE(IGNORE)"] {
        store
            .conn
            .execute_batch(&format!(
                "CREATE TRIGGER deny_archive BEFORE DELETE ON root_asks BEGIN SELECT {raise}; END;"
            ))
            .unwrap();
        assert!(store.archive_project(&scope, 12).is_err(), "{raise}");
        store.conn.execute_batch("DROP TRIGGER deny_archive").unwrap();
        assert!(store.archive_scope(&query.project).unwrap() == scope);
        assert_eq!(store.desktop_decisions().unwrap().len(), 1);
        assert_eq!(
            store.root_asks().unwrap().as_slice(),
            std::slice::from_ref(&ask),
            "{raise}"
        );
        let page = store.project_goals(&query, true).unwrap();
        assert!(!page.idle);
        let row = &page.status[&first];
        assert_eq!(row.kind, GoalAttention::Decision);
        assert_eq!(row.desktop_asks[0].id, ask.id);
        assert!(store.change_goal(&finish, true, GoalActor::Drawer, 13).is_err());
    }
    tree.reopen();
    let store = &tree.store;
    assert_eq!(store.root_asks().unwrap(), [ask]);
    assert_eq!(store.desktop_decisions().unwrap().len(), 1);
    assert!(store.change_goal(&finish, true, GoalActor::Drawer, 31).is_err());
    store.archive_project(&scope, 32).unwrap();
    assert!(store.root_asks().unwrap().is_empty());
    assert!(store.stored_root_ask_threads().unwrap().is_empty());
    tree.close();
}

#[test]
fn project_capacity_finishing_a_thread_requires_durable_retirement() {
    let (tree, _, [first, _]) = setup("goal-thread-retired");
    let turn = start(&tree, &message(&first, 1, "one")).unwrap();
    let store = &tree.store;
    let ask = RootAskRecord {
        id: "ra-a".into(),
        thread_id: "book".into(),
        turn,
        request: "Private content".into(),
        title: "Private title".into(),
    };
    store.insert_root_ask(&ask, 11).unwrap();
    tree.end("book", &TurnState::Done);
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER deny_retirement BEFORE DELETE ON root_asks BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    assert!(store.forget_root_ask("ra-a").is_err());
    assert!(!store.finish_thread("book", turn, true).unwrap());
    store.conn.execute_batch("DROP TRIGGER deny_retirement").unwrap();
    store.forget_root_ask("ra-a").unwrap();
    assert!(store.finish_thread("book", turn, true).unwrap());
    tree.close();
}

#[test]
fn goal_status_old_evidence_cannot_make_an_empty_or_stopped_new_turn_ready_to_review() {
    let (tree, query, [first, _]) = setup("goal-status-generations");
    let turn = start(&tree, &message(&first, 1, "original")).unwrap();
    tree.store.append_answer("book", turn, "First result", 8).unwrap();
    tree.end("book", &TurnState::Done);
    tree.store
        .conn
        .execute(
            "INSERT INTO turn_changes(turn_id,project,files,file_count,incomplete,compared_at)
         SELECT id,'p-book','[]',0,1,20 FROM turns WHERE thread_id='book' AND turn_number=?1",
            [turn as i64],
        )
        .unwrap();
    tree.store
        .change_goal(&stop(&query, &first, 1), true, GoalActor::Drawer, 22)
        .unwrap();
    resume(&tree, &query, &first, 2);
    for (key, state) in [("stopped", TurnState::Stopped), ("empty", TurnState::Done)] {
        let latest = start(&tree, &message(&first, 3, key)).unwrap();
        tree.end("book", &state);
        let page = tree.store.project_goals(&query, true).unwrap();
        let row = &page.status[&first];
        assert_eq!(row.kind, GoalAttention::Waiting);
        assert_eq!(row.result.as_ref().unwrap().turn, latest);
        assert_eq!(row.result.as_ref().unwrap().state, state);
        assert_eq!(row.changes.as_ref().unwrap().turn, turn);
    }
    tree.close();
}

#[test]
fn a_turn_stop_reaches_the_goal_check_after_restart_without_finishing_the_goal() {
    let (mut tree, query, [goal, _]) = setup("goal-check-stopping");
    let turn = start(&tree, &message(&goal, 1, "check")).unwrap();
    let id = command(&tree, "book", turn, "cargo test", ActState::Working, "");
    tree.store.mark_turn_stopping("book", turn).unwrap();
    for _ in 0..2 {
        tree.reopen();
        let page = tree.store.project_goals(&query, true).unwrap();
        let check = page.status[&goal].check.as_ref().unwrap();
        assert_eq!(check.id, id);
        assert_eq!(check.state, ActState::Stopped);
        assert_eq!(
            page.goals.iter().find(|g| g.goal == goal).unwrap().state,
            GoalState::Open
        );
    }
    tree.close();
}
